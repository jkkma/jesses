//! Versioned local job history. Recovery never restarts tools or touches media.
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use media_core::{AppError, JobSnapshot};
use serde::{Deserialize, Serialize};

// A full queue can retain 100 immutable grain tables of up to 256 KiB each.
// Allow their JSON escaping and bounded diagnostics without losing history.
const MAX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_JOBS: usize = 100;
static NEXT_WRITE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
pub(super) struct History {
    path: PathBuf,
    _lock: Arc<HistoryLock>,
}

struct HistoryLock {
    _file: fs::File,
}

#[cfg(unix)]
impl Drop for HistoryLock {
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;
        // A concurrent fork can inherit this open file description until exec
        // applies CLOEXEC. Closing our last descriptor alone leaves flock held
        // by that child. Release it explicitly when the final history/write
        // owner drops, so a new manager can reopen the history immediately.
        // SAFETY: the uniquely owned file remains open throughout this call.
        unsafe { libc::flock(self._file.as_raw_fd(), libc::LOCK_UN) };
    }
}

#[derive(Serialize, Deserialize)]
struct Record {
    version: u32,
    jobs: Vec<JobSnapshot>,
}

fn error(path: &Path, detail: impl std::fmt::Display) -> AppError {
    super::files::error(
        "JOB_HISTORY_FAILED",
        format!(
            "Job history at {} could not be read or saved: {detail}. Existing history and media were preserved.",
            path.display()
        ),
        path,
    )
}

impl History {
    pub async fn open(directory: PathBuf) -> Result<(Self, Vec<JobSnapshot>), AppError> {
        tokio::task::spawn_blocking(move || {
            fs::create_dir_all(&directory).map_err(|e| error(&directory, e))?;
            let lock_path = directory.join("jobs.lock");
            let mut options = OpenOptions::new();
            options.read(true).write(true).create(true).truncate(false);
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                options.share_mode(0);
            }
            let lock = options.open(&lock_path).map_err(|e| {
                error(
                    &lock_path,
                    format!("another instance may be using this history: {e}"),
                )
            })?;
            #[cfg(unix)]
            {
                use std::os::fd::AsRawFd;
                // The exclusive lock lives as long as the manager and its writes.
                if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
                    return Err(error(&lock_path, "another instance is using this history"));
                }
            }
            let history = Self {
                path: directory.join("jobs.json"),
                _lock: Arc::new(HistoryLock { _file: lock }),
            };
            let jobs = history.read()?;
            Ok((history, jobs))
        })
        .await
        .map_err(|e| AppError::new("JOB_HISTORY_FAILED", e.to_string(), None))?
    }

    fn read(&self) -> Result<Vec<JobSnapshot>, AppError> {
        let file = match fs::File::open(&self.path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(error(&self.path, e)),
        };
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| error(&self.path, e))?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(error(&self.path, "history exceeds its size limit"));
        }
        let record: Record = serde_json::from_slice(&bytes).map_err(|e| error(&self.path, e))?;
        if record.version != 1 || record.jobs.len() > MAX_JOBS {
            return Err(error(
                &self.path,
                "unsupported history version or record count",
            ));
        }
        let mut ids = std::collections::HashSet::new();
        for job in &record.jobs {
            if job.id.is_empty() || !ids.insert(&job.id) {
                return Err(error(&self.path, "invalid or repeated job identifier"));
            }
            if let Some(request) = &job.mux_request
                && (job.encode_settings.is_some()
                    || job.recovery.is_some()
                    || !super::mux::summary(request).is_ok_and(|summary| summary == job.request))
            {
                return Err(error(&self.path, "inconsistent multi-source remux history"));
            }
        }
        Ok(record.jobs)
    }

    // The manager serializes calls while holding its state lock, so an older
    // snapshot cannot win a race against a terminal-state write.
    pub async fn save(&self, jobs: Vec<JobSnapshot>) -> Result<(), AppError> {
        let history = self.clone();
        tokio::task::spawn_blocking(move || history.write(jobs))
            .await
            .map_err(|e| AppError::new("JOB_HISTORY_FAILED", e.to_string(), None))?
    }

    fn write(&self, mut jobs: Vec<JobSnapshot>) -> Result<(), AppError> {
        if jobs.len() > MAX_JOBS {
            return Err(error(&self.path, "history exceeds its job limit"));
        }
        // Disk logs hold diagnostics; persisted history needs only a bounded
        // summary, even after 100 verbose jobs.
        for job in &mut jobs {
            job.encoder_progress = None;
            let discarded = job.logs.len().saturating_sub(30);
            job.log_start_sequence = job.log_start_sequence.saturating_add(discarded as u64);
            job.logs.drain(..discarded);
            for line in &mut job.logs {
                if let Some((end, _)) = line.char_indices().nth(500) {
                    line.truncate(end);
                }
            }
        }
        let bytes =
            serde_json::to_vec(&Record { version: 1, jobs }).map_err(|e| error(&self.path, e))?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(error(&self.path, "history exceeds its size limit"));
        }
        let temporary = self.path.with_file_name(format!(
            ".jobs-{}-{}.tmp",
            std::process::id(),
            NEXT_WRITE.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)
            .map_err(|e| error(&self.path, e))?;
        let result = (|| {
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            // Same-directory rename replaces the old record only after the new
            // bytes have been flushed. Never truncate the last successful save.
            fs::rename(&temporary, &self.path)?;
            #[cfg(unix)]
            fs::File::open(self.path.parent().expect("history directory"))?.sync_all()?;
            Ok::<_, std::io::Error>(())
        })();
        if let Err(cause) = result {
            // This path was reserved with create_new by this exact operation.
            let _ = fs::remove_file(&temporary);
            return Err(error(&self.path, cause));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::{MAX_LOG_LINES, append_log};

    #[tokio::test]
    async fn job_log_sequence_survives_rollover_and_history_compaction() {
        let path = std::env::temp_dir().join(format!(
            "jesses-history-log-{}-{}",
            std::process::id(),
            NEXT_WRITE.fetch_add(1, Ordering::Relaxed)
        ));
        let mut job: JobSnapshot = serde_json::from_value(serde_json::json!({
            "id": "saved", "state": "stopped", "logs": ["legacy"],
            "request": {"inputPath": "a.mkv", "outputPath": "b.mkv", "streamIndices": []}
        }))
        .unwrap();
        assert_eq!(job.log_start_sequence, 0);
        for _ in 0..MAX_LOG_LINES + 7 {
            append_log(&mut job, "duplicate diagnostic".into());
        }
        assert_eq!(job.logs.len(), MAX_LOG_LINES);
        assert_eq!(job.log_start_sequence, 8);
        let next_sequence = job.log_start_sequence + job.logs.len() as u64;

        let (history, _) = History::open(path.clone()).await.unwrap();
        history.save(vec![job]).await.unwrap();
        drop(history);
        let (history, mut jobs) = History::open(path.clone()).await.unwrap();
        let mut restored = jobs.pop().unwrap();
        assert_eq!(restored.logs, vec!["duplicate diagnostic"; 30]);
        assert_eq!(
            restored.log_start_sequence + restored.logs.len() as u64,
            next_sequence
        );
        append_log(&mut restored, "first line since restart".into());
        assert_eq!(
            restored.log_start_sequence + restored.logs.len() as u64,
            next_sequence + 1
        );
        drop(history);
        fs::remove_file(path.join("jobs.json")).unwrap();
        fs::remove_file(path.join("jobs.lock")).unwrap();
        fs::remove_dir(path).unwrap();
    }

    #[tokio::test]
    async fn full_grain_queue_survives_history_restart() {
        use media_core::{
            Av1anGrainSettings, EncodeBackend, EncodeSettings, JobState, RemuxRequest,
        };
        let path = std::env::temp_dir().join(format!(
            "jesses-history-grain-{}-{}",
            std::process::id(),
            NEXT_WRITE.fetch_add(1, Ordering::Relaxed)
        ));
        let mut table = String::from("filmgrn1\n");
        for frame in 0..12_000 {
            table.push_str(&format!("E {} {} 1 2 1\n", frame * 10, (frame + 1) * 10));
        }
        assert!(table.len() > 200_000 && table.len() <= 262_144);
        crate::utilities::validate_grain_table(table.as_bytes()).unwrap();
        let settings = EncodeSettings {
            backend: EncodeBackend::Av1an,
            av1an_grain: Some(Av1anGrainSettings {
                table: Some(table),
                denoise: false,
                denoise_strength: 4,
            }),
            ..Default::default()
        };
        let jobs = (0..100)
            .map(|index| JobSnapshot {
                id: format!("grain-{index}"),
                state: JobState::Queued,
                request: RemuxRequest {
                    input_path: format!("source-{index}.mkv"),
                    output_path: format!("output-{index}.mkv"),
                    stream_indices: vec![0],
                },
                mux_request: None,
                encode_settings: Some(settings.clone()),
                edited_command: None,
                recovery: None,
                standalone_recovery: None,
                input_size_bytes: None,
                output_size_bytes: None,
                encoder_progress: None,
                progress_seconds: None,
                duration_seconds: None,
                log_start_sequence: 0,
                logs: vec![],
                error: None,
                log_path: None,
            })
            .collect::<Vec<_>>();
        let (history, _) = History::open(path.clone()).await.unwrap();
        history.save(jobs.clone()).await.unwrap();
        assert!(fs::metadata(path.join("jobs.json")).unwrap().len() > 4 * 1024 * 1024);
        drop(history);
        let (reopened, restored) = History::open(path.clone()).await.unwrap();
        assert_eq!(restored, jobs);
        drop(reopened);
        fs::remove_file(path.join("jobs.json")).unwrap();
        fs::remove_file(path.join("jobs.lock")).unwrap();
        fs::remove_dir(path).unwrap();
    }

    #[tokio::test]
    async fn malformed_and_future_history_is_preserved() {
        let path = std::env::temp_dir().join(format!(
            "jesses-history-invalid-{}-{}",
            std::process::id(),
            NEXT_WRITE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let file = path.join("jobs.json");
        for bytes in [b"incomplete".as_slice(), br#"{"version":2,"jobs":[]}"#] {
            fs::write(&file, bytes).unwrap();
            assert!(History::open(path.clone()).await.is_err());
            assert_eq!(fs::read(&file).unwrap(), bytes);
        }
        fs::remove_file(file).unwrap();
        fs::remove_file(path.join("jobs.lock")).unwrap();
        fs::remove_dir(path).unwrap();
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn last_history_owner_unlocks_even_with_an_inherited_descriptor() {
        let path = std::env::temp_dir().join(format!(
            "jesses-history-inherited-{}-{}",
            std::process::id(),
            NEXT_WRITE.fetch_add(1, Ordering::Relaxed)
        ));
        let (history, _) = History::open(path.clone()).await.unwrap();
        history.save(vec![]).await.unwrap();
        // dup and fork preserve the same open file description. A concurrent
        // child can retain this descriptor until exec applies CLOEXEC.
        let inherited = history._lock._file.try_clone().unwrap();
        let writer = history.clone();
        drop(history);
        assert!(History::open(path.clone()).await.is_err());
        drop(writer);
        let (reopened, _) = History::open(path.clone()).await.unwrap();
        drop(inherited);
        assert!(History::open(path.clone()).await.is_err());
        drop(reopened);
        fs::remove_dir_all(path).unwrap();
    }

    #[tokio::test]
    async fn atomic_updates_replace_existing_history() {
        let path = std::env::temp_dir().join(format!(
            "jesses-history-atomic-{}-{}",
            std::process::id(),
            NEXT_WRITE.fetch_add(1, Ordering::Relaxed)
        ));
        let (history, jobs) = History::open(path.clone()).await.unwrap();
        assert!(jobs.is_empty());
        history.save(vec![]).await.unwrap();
        history.save(vec![]).await.unwrap();
        assert!(
            History::open(path.clone()).await.is_err(),
            "another instance cannot overwrite active history"
        );
        drop(history);
        assert!(History::open(path.clone()).await.unwrap().1.is_empty());
        assert_eq!(fs::read_dir(&path).unwrap().count(), 2);
        fs::remove_file(path.join("jobs.json")).unwrap();
        fs::remove_file(path.join("jobs.lock")).unwrap();
        fs::remove_dir(path).unwrap();
    }

    #[tokio::test]
    async fn inconsistent_mux_receipts_are_preserved_and_block_admission() {
        use media_core::{JobState, MuxRequest, MuxSource, MuxTrack};
        let path = std::env::temp_dir().join(format!(
            "jesses-history-mux-{}-{}",
            std::process::id(),
            NEXT_WRITE.fetch_add(1, Ordering::Relaxed)
        ));
        let request = MuxRequest {
            sources: vec![MuxSource {
                id: "source".into(),
                input_path: path.join("source.mkv").to_string_lossy().into_owned(),
            }],
            tracks: vec![MuxTrack {
                source_id: "source".into(),
                stream_index: 7,
                title: None,
                language: None,
                default: None,
                forced: None,
            }],
            metadata_source_id: "source".into(),
            chapters_source_id: None,
            output_path: path.join("output.mkv").to_string_lossy().into_owned(),
        };
        let (history, _) = History::open(path.clone()).await.unwrap();
        history
            .save(vec![JobSnapshot {
                id: "mux".into(),
                state: JobState::Running,
                request: super::super::mux::summary(&request).unwrap(),
                mux_request: Some(request.clone()),
                encode_settings: None,
                edited_command: None,
                recovery: None,
                standalone_recovery: None,
                input_size_bytes: None,
                output_size_bytes: None,
                encoder_progress: None,
                progress_seconds: None,
                duration_seconds: None,
                log_start_sequence: 0,
                logs: vec![],
                error: None,
                log_path: None,
            }])
            .await
            .unwrap();
        let record_path = path.join("jobs.json");
        let original = fs::read(&record_path).unwrap();
        drop(history);
        assert_eq!(
            History::open(path.clone()).await.unwrap().1[0]
                .mux_request
                .as_ref(),
            Some(&request)
        );
        for mismatch in 0..3 {
            let mut record: serde_json::Value = serde_json::from_slice(&original).unwrap();
            match mismatch {
                0 => record["jobs"][0]["request"]["streamIndices"] = serde_json::json!([99]),
                1 => {
                    record["jobs"][0]["encodeSettings"] =
                        serde_json::to_value(media_core::EncodeSettings::default()).unwrap()
                }
                _ => {
                    record["jobs"][0]["muxRequest"]["tracks"][0]["sourceId"] =
                        serde_json::json!("removed")
                }
            }
            let malformed = serde_json::to_vec(&record).unwrap();
            fs::write(&record_path, &malformed).unwrap();
            assert!(History::open(path.clone()).await.is_err());
            assert_eq!(fs::read(&record_path).unwrap(), malformed);
        }
        fs::remove_dir_all(path).unwrap();
    }
}
