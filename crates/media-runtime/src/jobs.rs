//! Sequential media jobs with immutable requests and optional durable history.
//! Interrupted jobs are reported after restart and never automatically resumed.

pub(crate) mod sequence;
pub use sequence::{import_image_sequence, release_image_sequence};
mod attachments;
pub use attachments::extract_attachment;
mod audio;
mod av1an;
pub use av1an::{av1an_encoder_helper_main, configure_av1an_encoder_helper};
mod av1an_preprocess;
#[cfg(test)]
mod batch_tests;
mod cadence;
pub(crate) mod command_edit;
mod container;
mod conversion;
mod cover_art;
mod encode;
mod source_copy;
mod source_copy_packets;
mod source_queue;
pub(crate) use encode::frame_scan::parse as parse_frame_records;
pub(crate) fn available_space(path: &Path) -> Result<u64, AppError> {
    source_normalization::available(path)
}
pub(crate) async fn prepare_utility_container<'a>(
    input: &'a Temporary,
    output: &Path,
    id: &str,
    cancel: &watch::Receiver<bool>,
    scratch: &'a mut Vec<Temporary>,
) -> Result<&'a Temporary, AppError> {
    Ok(container::prepare(
        input,
        output,
        id,
        cancel,
        container::Verification::Remux,
        None,
        false,
        scratch,
    )
    .await?
    .map_or(input, |prepared| prepared.artifact))
}
pub(crate) async fn verify_utility_packets(
    ffprobe: &Path,
    source: &Path,
    output: &Path,
    cancel: &watch::Receiver<bool>,
) -> Result<(), AppError> {
    let original = probe(ffprobe, source, cancel, None).await?;
    let actual = probe(ffprobe, output, cancel, None).await?;
    if original.streams.len() != actual.streams.len() {
        return Err(AppError::new(
            "UTILITY_VALIDATION_FAILED",
            "Metadata editing changed the stream count.",
            None,
        ));
    }
    for (left, right) in original.streams.iter().zip(&actual.streams) {
        if matches!(
            left.codec_type.as_deref(),
            Some("video" | "audio" | "subtitle")
        ) {
            mux::verify_container_packets(ffprobe, source, left, output, right.index, cancel)
                .await?;
        }
    }
    Ok(())
}
mod encode_settings;
mod external_tracks;
pub use encode::preview_encode_plan;
mod encode_plan;
mod encoding_preferences;
pub(crate) mod files;
mod history;
pub(crate) mod images;
pub use images::run_image_job;
mod dynamic_hdr;
mod log_retention;
mod metadata;
mod mux;
mod output_counts;
mod output_metadata;
pub(crate) mod parameters;
pub(crate) mod qtgmc;
mod rate_control;
#[cfg(test)]
mod real_tests;
mod recovery_actions;
#[cfg(test)]
mod recovery_tests;
mod reports;
pub(super) mod source_filters;
mod source_normalization;
mod standalone_recovery;
mod subtitles;
pub use reports::export_analysis;
mod source_picture_metadata;
mod source_timing;
mod trim;
mod trim_subtitle_verify;

use std::{
    collections::HashSet,
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};

use media_core::{
    AppError, BatchEncodeInput, BatchEncodePreview, BatchEncodeRequest, EncodeRequest,
    EncodeSettings, JobSnapshot, JobState, RemuxRequest,
};
use tokio::sync::{Mutex, Notify, mpsc, watch};

use crate::{
    discovery::find_executable,
    supervisor::{self, CommandSpec, ProcessEvent, SupervisorError},
};
use files::{Source, Temporary};
use metadata::Document;

const MAX_LOG_LINES: usize = 150;
const MAX_HISTORY: usize = 100;
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

struct Entry {
    command_review: Option<Arc<command_edit::Session>>,
    pause: supervisor::PauseControl,
    phase_before_pause: Option<JobState>,
    snapshot: JobSnapshot,
    cancel: watch::Sender<bool>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl Entry {
    fn set_active_phase(&mut self, phase: JobState) {
        if phase != JobState::Running {
            self.snapshot.encoder_progress = None;
        }
        match self.snapshot.state {
            JobState::Paused => self.phase_before_pause = Some(phase),
            JobState::Canceling | JobState::Stopping => {}
            _ => self.snapshot.state = phase,
        }
    }
}

struct Preflight {
    cancel: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

#[derive(Default)]
struct State {
    entries: Vec<Entry>,
    preflights: Vec<Preflight>,
    shutting_down: bool,
    storage_error: Option<AppError>,
    submission_epoch: u64,
}

#[derive(Clone)]
pub struct JobManager {
    command_edits: command_edit::Sessions,
    state: Arc<Mutex<State>>,
    log_dir: Arc<PathBuf>,
    history: Option<history::History>,
    execution: Arc<Mutex<()>>,
    queue_changed: Arc<Notify>,
}

pub struct CompletionJob {
    pub id: String,
    pub state: JobState,
    pub output_path: String,
}

fn canceled() -> AppError {
    AppError::new(
        "JOB_CANCELED",
        "The job was canceled. No output was published.",
        None,
    )
}

fn batch_canceled() -> AppError {
    AppError::new(
        "BATCH_CANCELED",
        "Stop Queue canceled this batch while its sources were being checked. No jobs were added.",
        None,
    )
}

fn check_cancel(cancel: &watch::Receiver<bool>) -> Result<(), AppError> {
    if *cancel.borrow() {
        Err(canceled())
    } else {
        Ok(())
    }
}

fn process_error(error: SupervisorError, path: &Path) -> AppError {
    let code = match &error {
        SupervisorError::Cancelled => "JOB_CANCELED",
        SupervisorError::Timeout | SupervisorError::InactivityTimeout => "JOB_TIMEOUT",
        SupervisorError::OutputLimit => "PROBE_OUTPUT_LIMIT",
        _ => "TOOL_FAILED",
    };
    files::error(code, error.to_string(), path)
}

impl JobManager {
    pub fn new(log_dir: PathBuf) -> Self {
        Self {
            command_edits: Default::default(),
            state: Arc::new(Mutex::new(State::default())),
            log_dir: Arc::new(log_dir),
            history: None,
            execution: Arc::new(Mutex::new(())),
            queue_changed: Arc::new(Notify::new()),
        }
    }

    pub async fn open(log_dir: PathBuf, history_dir: PathBuf) -> Self {
        let mut manager = Self::new(log_dir);
        match history::History::open(history_dir).await {
            Ok((history, snapshots)) => {
                manager.history = Some(history);
                let mut state = manager.state.lock().await;
                for mut snapshot in snapshots {
                    if snapshot.encode_settings.as_ref().is_some_and(|settings| {
                        settings.backend == media_core::EncodeBackend::Av1an
                    }) && snapshot.recovery.is_some()
                    {
                        let saved = snapshot.clone();
                        match tokio::task::spawn_blocking(move || {
                            av1an::restore_interrupted_source_cut(&saved)
                        })
                        .await
                        {
                            Ok(Ok(Some((settings, command, recovery)))) => {
                                snapshot.encode_settings = Some(settings);
                                snapshot.edited_command = command;
                                snapshot.recovery = Some(recovery);
                                append_log(&mut snapshot,"Interrupted New Settings source-cut review restored the last committed recipe/source/tool stamps; only remaining cache receipts are retained.".into());
                            }
                            Ok(Ok(None)) => {}
                            Ok(Err(error)) => append_log(
                                &mut snapshot,
                                format!(
                                    "Source-cut review recovery was not admitted: {}",
                                    error.message
                                ),
                            ),
                            Err(cause) => append_log(
                                &mut snapshot,
                                format!("Source-cut review inspection did not complete: {cause}"),
                            ),
                        }
                    }
                    if let Some(settings) = snapshot.encode_settings.as_ref()
                        && settings.backend == media_core::EncodeBackend::Standalone
                    {
                        let id = snapshot.id.clone();
                        let request = snapshot.request.clone();
                        let settings = settings.clone();
                        let saved = snapshot.standalone_recovery.clone();
                        match tokio::task::spawn_blocking(move || {
                            standalone_recovery::discover_locator(
                                &id,
                                &request,
                                &settings,
                                saved.as_ref(),
                            )
                        })
                        .await
                        {
                            Ok(Ok(Some(discovered)))
                                if snapshot.standalone_recovery.as_ref() != Some(&discovered) =>
                            {
                                snapshot.standalone_recovery = Some(discovered);
                                append_log(
                                    &mut snapshot,
                                    "A complete standalone encoder phase was recovered from its job-bound durable manifest. Resume will reverify source content, tools, settings, the processing plan, and every artifact before execution."
                                        .into(),
                                );
                            }
                            Ok(Ok(_)) => {}
                            Ok(Err(error)) => append_log(
                                &mut snapshot,
                                format!(
                                    "Standalone recovery was not admitted during restore: {}",
                                    error.message
                                ),
                            ),
                            Err(cause) => append_log(
                                &mut snapshot,
                                format!("Standalone recovery inspection did not complete: {cause}"),
                            ),
                        }
                    }
                    if snapshot.recovery.is_none()
                        && snapshot.standalone_recovery.is_none()
                        && let Some(settings) = snapshot.encode_settings.as_ref()
                        && let Err(error) =
                            source_normalization::discard(&snapshot.id, &snapshot.request, settings)
                                .and_then(|()| {
                                    source_normalization::av1an_trim::discard(
                                        &snapshot.id,
                                        &snapshot.request,
                                        settings,
                                    )
                                })
                    {
                        append_log(
                            &mut snapshot,
                            format!(
                                "Canonical source cleanup during restore was not admitted: {}",
                                error.message
                            ),
                        );
                    }
                    let was_unfinished = !snapshot.state.is_terminal();
                    let is_copy_job = snapshot.encode_settings.is_none();
                    let inspect_interrupted_temporaries =
                        is_copy_job && (was_unfinished || snapshot.state == JobState::Interrupted);
                    let interrupted_temporary_reports = if inspect_interrupted_temporaries {
                        files::interrupted_temporary_paths(
                            &snapshot.id,
                            Path::new(&snapshot.request.output_path),
                        )
                        .into_iter()
                        .filter_map(|path| match std::fs::symlink_metadata(&path) {
                            Ok(_) => Some((
                                path.clone(),
                                format!(
                                    "An entry remains at this interrupted job's former temporary pathname: {}. Its identity cannot be re-established after restart, so it was preserved and will not be reused automatically.",
                                    path.display()
                                ),
                            )),
                            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                            Err(error) => Some((
                                path.clone(),
                                format!(
                                    "This interrupted job's former temporary pathname could not be checked safely and was left untouched: {} ({error}).",
                                    path.display()
                                ),
                            )),
                        })
                        .collect::<Vec<_>>()
                    } else {
                        Vec::new()
                    };
                    let copy_interrupted_message = if interrupted_temporary_reports.is_empty() {
                        "The previous copy attempt ended before completion was recorded. Remux and multi-source mux work cannot be resumed; start a new job. No processes were restarted or old files deleted."
                    } else {
                        "The previous copy attempt ended before completion was recorded and cannot be resumed. One or more entries remain at former temporary pathnames; review the job log. They were preserved because ownership cannot be re-established after restart."
                    };
                    if was_unfinished {
                        snapshot.state = JobState::Interrupted;
                        snapshot.error = Some(AppError::new(
                            "JOB_INTERRUPTED",
                            if is_copy_job {
                                copy_interrupted_message
                            } else if interrupted_temporary_reports.is_empty() {
                                "The previous session ended before completion was recorded. Saved encoder work can be resumed after verification; no processes were restarted or old files deleted."
                            } else {
                                "The previous session ended before completion was recorded. One or more entries remain at former temporary pathnames; review the job log. They were preserved because ownership cannot be re-established after restart."
                            },
                            Some(snapshot.request.output_path.clone()),
                        ));
                        append_log(
                            &mut snapshot,
                            if is_copy_job {
                                "Interrupted copy job restored for review. It cannot be resumed; start a new remux or multi-source mux job after reviewing any retained pathname reports."
                                .into()
                            } else {
                                "Interrupted job restored for review. Resume is available only for verified saved work and must be requested explicitly."
                                .into()
                            },
                        );
                    } else if is_copy_job
                        && snapshot
                            .error
                            .as_ref()
                            .is_some_and(|error| error.code == "JOB_INTERRUPTED")
                    {
                        snapshot
                            .error
                            .as_mut()
                            .expect("checked interrupted error")
                            .message = copy_interrupted_message.into();
                        if !snapshot.logs.iter().any(|line| {
                            line.contains(
                                "cannot be resumed; start a new remux or multi-source mux",
                            )
                        }) {
                            append_log(
                                &mut snapshot,
                                "Interrupted copy job restored for review. It cannot be resumed; start a new remux or multi-source mux job after reviewing any retained pathname reports."
                                    .into(),
                            );
                        }
                    }
                    for (path, report) in interrupted_temporary_reports {
                        let name = path.file_name().and_then(|name| name.to_str());
                        if !name.is_some_and(|name| {
                            snapshot.logs.iter().any(|line| line.contains(name))
                        }) {
                            append_log(&mut snapshot, report);
                        }
                    }
                    let (cancel, _) = watch::channel(true);
                    state.entries.push(Entry {
                        command_review: None,
                        pause: Default::default(),
                        phase_before_pause: None,
                        snapshot,
                        cancel,
                        task: None,
                    });
                }
                let _ = manager.persist(&mut state).await;
                let known: HashSet<String> = state
                    .entries
                    .iter()
                    .map(|entry| entry.snapshot.id.clone())
                    .collect();
                let log_dir = manager.log_dir.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    log_retention::remove_orphans(&log_dir, &known, SystemTime::now())
                })
                .await;
            }
            // Without a readable history no log can be shown to be orphaned.
            Err(error) => manager.state.lock().await.storage_error = Some(error),
        }
        manager
    }

    pub async fn ready(&self) -> Result<(), AppError> {
        self.state
            .lock()
            .await
            .storage_error
            .clone()
            .map_or(Ok(()), Err)
    }

    async fn persist(&self, state: &mut State) -> Result<(), AppError> {
        if let Some(error) = &state.storage_error {
            return Err(error.clone());
        }
        if let Some(history) = &self.history
            && let Err(error) = history
                .save(state.entries.iter().map(|e| e.snapshot.clone()).collect())
                .await
        {
            for entry in &mut state.entries {
                if !entry.snapshot.state.is_terminal() {
                    entry.cancel.send_replace(true);
                }
                append_log(&mut entry.snapshot, error.message.clone());
                entry.snapshot.error = Some(error.clone());
            }
            state.storage_error = Some(error.clone());
            return Err(error);
        }
        Ok(())
    }

    pub async fn start_remux(&self, request: RemuxRequest) -> Result<JobSnapshot, AppError> {
        self.start_job(request, None, false).await
    }

    pub async fn start_encode(&self, request: EncodeRequest) -> Result<JobSnapshot, AppError> {
        encode::validate_settings(&request.settings)?;
        self.start_job(request.source, Some(request.settings), false)
            .await
    }

    pub async fn enqueue_encode(&self, request: EncodeRequest) -> Result<JobSnapshot, AppError> {
        encode::validate_settings(&request.settings)?;
        self.start_job(request.source, Some(request.settings), true)
            .await
    }

    pub async fn preview_encode_batch(
        &self,
        request: BatchEncodeRequest,
    ) -> Result<BatchEncodePreview, AppError> {
        self.preview_encode_batch_inner(request, None).await
    }

    pub async fn preview_encode_batch_cancellable(
        &self,
        request: BatchEncodeRequest,
        cancel: watch::Receiver<bool>,
    ) -> Result<BatchEncodePreview, AppError> {
        self.preview_encode_batch_inner(request, Some(cancel)).await
    }

    async fn preview_encode_batch_inner(
        &self,
        request: BatchEncodeRequest,
        cancel: Option<watch::Receiver<bool>>,
    ) -> Result<BatchEncodePreview, AppError> {
        if cancel.as_ref().is_some_and(|cancel| *cancel.borrow()) {
            return Err(batch_canceled());
        }
        // Per-file source snapshots can all disable video even when an old
        // draft retains a hardware selector. Only an effective encode uses it.
        let validation_mode = if request.inputs.iter().any(|input| {
            input.video_mode.unwrap_or(request.video_mode) == media_core::VideoMode::Encode
        }) {
            media_core::VideoMode::Encode
        } else {
            request
                .inputs
                .first()
                .and_then(|input| input.video_mode)
                .unwrap_or(request.video_mode)
        };
        let mut validation = EncodeSettings {
            cover_stream_index: None,
            encoding_preferences: request.encoding_preferences,
            constant_quantizer: request.constant_quantizer,
            source_nvenc_quality: request.source_nvenc_quality,
            source_trim: request.source_trim,
            hdr_metadata: request.hdr_metadata.clone(),
            video_mode: validation_mode,
            external_tracks: Vec::new(),
            track_overrides: Vec::new(),
            track_order: Vec::new(),
            metadata_source_path: None,
            chapters_source_path: None,
            copy_metadata: request.copy_metadata,
            copy_chapters: request.copy_chapters,
            output_metadata: None,
            mov_timecode_track: None,
            parameters: request.parameters.clone(),
            temporal: None,
            av1an_options: request.av1an_options,
            output_pixel_format: request.output_pixel_format,
            av1an_grain: request.av1an_grain.clone(),
            av1an_filters: request.av1an_filters.clone(),
            source_filters: request.source_filters,
            rate_control: request.rate_control,
            tone_map: None,
            trim: None,
            subtitles: Vec::new(),
            framing: Default::default(),
            audio: Vec::new(),
            video_stream_index: 0,
            crf: request.crf,
            preset: request.preset,
            lossless: request.lossless,
            svt_crf_quarter_steps: request.svt_crf_quarter_steps,
            svt_preset: request.svt_preset,
            film_grain: request.film_grain,
            lineart_psy_bias: request.lineart_psy_bias,
            texture_psy_bias: request.texture_psy_bias,
            hdr_tune: request.hdr_tune,
            hdr10_fallback: request.hdr10_fallback,
            backend: request.backend,
            encoder: request.encoder,
            workers: request.workers,
        };
        if validation_mode != media_core::VideoMode::Encode
            && request.video_mode == media_core::VideoMode::Encode
        {
            crate::batch::clear_inactive_picture(&mut validation);
        }
        encode::validate_settings(&validation)?;
        let (queued, epoch) = {
            let state = self.state.lock().await;
            let queued: Vec<_> = state
                .entries
                .iter()
                .filter(|entry| !entry.snapshot.state.is_terminal())
                .map(|entry| entry.snapshot.request.output_path.clone())
                .collect();
            (queued, state.submission_epoch)
        };
        let reserved = queued
            .iter()
            .map(|path| {
                crate::batch::destination_key(Path::new(path))
                    .unwrap_or_else(|_| crate::batch::path_key(Path::new(path)))
            })
            .collect();
        crate::batch::preview(self, request, reserved, epoch, cancel).await
    }

    pub(crate) async fn inspect_encode_source(
        &self,
        input: &BatchEncodeInput,
        settings: &EncodeSettings,
        epoch: u64,
        request_cancel: Option<watch::Receiver<bool>>,
    ) -> Result<media_core::MediaFile, AppError> {
        let input = input.clone();
        let settings = settings.clone();
        self.run_preflight(epoch, move |cancel| async move {
            if let Some(request_cancel) = request_cancel {
                if *request_cancel.borrow() { return Err(batch_canceled()); }
                let (joined, receiver) = watch::channel(false);
                let work = inspect_encode_source(&input, &settings, &receiver);
                tokio::pin!(work);
                tokio::select! {
                    result = &mut work => result,
                    _ = wait_cancel(request_cancel) => { joined.send_replace(true); let _ = work.await; Err(batch_canceled()) },
                    _ = wait_cancel(cancel) => { joined.send_replace(true); let _ = work.await; Err(batch_canceled()) },
                }
            } else { inspect_encode_source(&input, &settings, &cancel).await }
        })
        .await
    }

    async fn run_preflight<T, F, Fut>(&self, epoch: u64, action: F) -> Result<T, AppError>
    where
        T: Send + 'static,
        F: FnOnce(watch::Receiver<bool>) -> Fut,
        Fut: Future<Output = Result<T, AppError>> + Send + 'static,
    {
        let mut state = self.state.lock().await;
        if state.shutting_down {
            return Err(AppError::new(
                "APP_CLOSING",
                "The application is closing; source inspection cannot start.",
                None,
            ));
        }
        if epoch != state.submission_epoch {
            return Err(batch_canceled());
        }
        if let Some(error) = &state.storage_error {
            return Err(error.clone());
        }
        state.preflights.retain(|entry| !entry.task.is_finished());
        let (cancel, receiver) = watch::channel(false);
        let (sender, result) = tokio::sync::oneshot::channel();
        let work = action(receiver);
        let task = tokio::spawn(async move {
            let result = work.await.map_err(|error| {
                if error.code == "JOB_CANCELED" {
                    batch_canceled()
                } else {
                    error
                }
            });
            let _ = sender.send(result);
        });
        state.preflights.push(Preflight { cancel, task });
        drop(state);
        result
            .await
            .map_err(|e| AppError::new("PREFLIGHT_FAILED", e.to_string(), None))?
    }

    /// Admit one immutable batch with a single durable write. Expensive probes
    /// happen before the lock; admission rechecks destinations/capacity while
    /// Stop Queue and other submissions are excluded by the same state lock.
    pub async fn enqueue_encode_batch(
        &self,
        requests: Vec<EncodeRequest>,
    ) -> Result<Vec<JobSnapshot>, AppError> {
        let epoch = self.state.lock().await.submission_epoch;
        crate::batch::validate_batch_len(requests.len())?;
        let mut prepared = Vec::with_capacity(requests.len());
        for mut request in requests {
            if epoch != self.state.lock().await.submission_epoch {
                return Err(batch_canceled());
            }
            encode::validate_settings(&request.settings)?;
            files::validate_encode_request(&request.source, &request.settings)?;
            let media = crate::batch::inspect_selection(
                self,
                &BatchEncodeInput {
                    video_mode: None,
                    temporal: request.settings.temporal,
                    tone_map: request.settings.tone_map,
                    trim: request.settings.trim,
                    subtitles: request.settings.subtitles.clone(),
                    framing: request.settings.framing,
                    audio: request.settings.audio.clone(),
                    input_path: request.source.input_path.clone(),
                    stream_indices: request.source.stream_indices.clone(),
                    video_stream_index: request.settings.video_stream_index,
                    cover_stream_index: request.settings.cover_stream_index,
                },
                &request.settings,
                epoch,
            )
            .await?;
            request.source.input_path = media.path;
            prepared.push(request);
        }
        self.admit_encode_batch_at_epoch(prepared, epoch).await
    }

    #[cfg(test)]
    async fn admit_encode_batch(
        &self,
        requests: Vec<EncodeRequest>,
    ) -> Result<Vec<JobSnapshot>, AppError> {
        let epoch = self.state.lock().await.submission_epoch;
        self.admit_encode_batch_at_epoch(requests, epoch).await
    }

    async fn admit_encode_batch_at_epoch(
        &self,
        requests: Vec<EncodeRequest>,
        epoch: u64,
    ) -> Result<Vec<JobSnapshot>, AppError> {
        crate::batch::validate_batch_len(requests.len())?;
        let mut state = self.state.lock().await;
        if epoch != state.submission_epoch {
            return Err(batch_canceled());
        }
        if let Some(error) = &state.storage_error {
            return Err(error.clone());
        }
        if state.shutting_down {
            return Err(AppError::new(
                "APP_CLOSING",
                "The application is closing; new jobs cannot start.",
                None,
            ));
        }
        let mut reserved: HashSet<_> = state
            .entries
            .iter()
            .filter(|entry| !entry.snapshot.state.is_terminal())
            .map(|entry| {
                crate::batch::destination_key(Path::new(&entry.snapshot.request.output_path))
                    .unwrap_or_else(|_| {
                        crate::batch::path_key(Path::new(&entry.snapshot.request.output_path))
                    })
            })
            .collect();
        let mut normalized = Vec::with_capacity(requests.len());
        for mut request in requests {
            files::validate_encode_request(&request.source, &request.settings)?;
            encode::validate_settings(&request.settings)?;
            let source = Source::open(Path::new(&request.source.input_path))?;
            let output = files::output_path(&request.source, &source)?;
            crate::batch::writable_directory(output.parent().expect("validated output parent"))?;
            if !reserved.insert(crate::batch::path_key(&output)) {
                return Err(files::error(
                    "OUTPUT_QUEUED",
                    "The batch or existing queue already reserves this output filename.",
                    &output,
                ));
            }
            request.source.input_path = source.path.to_string_lossy().into_owned();
            request.source.output_path = output.to_string_lossy().into_owned();
            normalized.push(request);
        }
        let remove_count = (state.entries.len() + normalized.len()).saturating_sub(MAX_HISTORY);
        let prune: HashSet<_> = state
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                entry.snapshot.state.is_terminal()
                    && entry.snapshot.recovery.is_none()
                    && entry.snapshot.standalone_recovery.is_none()
                    && entry.task.as_ref().is_none_or(|task| task.is_finished())
            })
            .take(remove_count)
            .map(|(index, _)| index)
            .collect();
        if prune.len() != remove_count {
            return Err(AppError::new(
                "QUEUE_FULL",
                "The whole batch does not fit in the queue. Wait for jobs to finish or submit fewer files.",
                None,
            ));
        }
        let mut staged = Vec::with_capacity(normalized.len());
        for request in normalized {
            let nonce = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let id = format!(
                "{}-{nonce}-{}",
                std::process::id(),
                NEXT_ID.fetch_add(1, Ordering::Relaxed)
            );
            let log_path = self.log_dir.join(format!("{id}.log"));
            let snapshot = JobSnapshot {
                id,
                state: JobState::Queued,
                request: request.source,
                mux_request: None,
                encode_settings: Some(request.settings),
                edited_command: None,
                recovery: None,
                standalone_recovery: None,
                input_size_bytes: None,
                output_size_bytes: None,
                encoder_progress: None,
                progress_seconds: None,
                duration_seconds: None,
                log_start_sequence: 0,
                logs: vec!["Media job admitted with an atomic batch.".into()],
                error: None,
                log_path: Some(log_path.to_string_lossy().into_owned()),
            };
            let (cancel, receiver) = watch::channel(false);
            staged.push((
                Entry {
                    command_review: None,
                    pause: Default::default(),
                    phase_before_pause: None,
                    snapshot,
                    cancel,
                    task: None,
                },
                receiver,
                log_path,
            ));
        }
        let mut persisted: Vec<_> = state
            .entries
            .iter()
            .enumerate()
            .filter(|(index, _)| !prune.contains(index))
            .map(|(_, entry)| entry.snapshot.clone())
            .collect();
        persisted.extend(staged.iter().map(|(entry, _, _)| entry.snapshot.clone()));
        if let Some(history) = &self.history
            && let Err(error) = history.save(persisted).await
        {
            // No staged entry has entered memory and no task has been spawned.
            // Existing jobs receive the same durability failure behavior as a
            // failed normal state transition.
            for entry in &mut state.entries {
                if !entry.snapshot.state.is_terminal() {
                    entry.cancel.send_replace(true);
                }
                append_log(&mut entry.snapshot, error.message.clone());
                entry.snapshot.error = Some(error.clone());
            }
            state.storage_error = Some(error.clone());
            self.queue_changed.notify_waiters();
            return Err(error);
        }
        let pruned_ids: HashSet<String> = prune
            .iter()
            .map(|&index| state.entries[index].snapshot.id.clone())
            .collect();
        let mut index = 0;
        state.entries.retain(|_| {
            let retain = !prune.contains(&index);
            index += 1;
            retain
        });
        log_retention::remove(&self.log_dir, &pruned_ids);
        let snapshots = staged
            .iter()
            .map(|(entry, _, _)| entry.snapshot.clone())
            .collect();
        for (mut entry, receiver, log_path) in staged {
            let worker = self.clone();
            let id = entry.snapshot.id.clone();
            entry.task = Some(tokio::spawn(async move {
                worker.run_queued(id, receiver, log_path).await;
            }));
            state.entries.push(entry);
        }
        self.queue_changed.notify_waiters();
        Ok(snapshots)
    }

    async fn start_job(
        &self,
        request: RemuxRequest,
        encode_settings: Option<EncodeSettings>,
        allow_queue: bool,
    ) -> Result<JobSnapshot, AppError> {
        self.admit_job(request, encode_settings, None, allow_queue)
            .await
    }

    async fn admit_job(
        &self,
        request: RemuxRequest,
        encode_settings: Option<EncodeSettings>,
        mux_request: Option<media_core::MuxRequest>,
        allow_queue: bool,
    ) -> Result<JobSnapshot, AppError> {
        self.admit_job_with_review(request, encode_settings, mux_request, allow_queue, None)
            .await
    }

    async fn admit_job_with_review(
        &self,
        request: RemuxRequest,
        encode_settings: Option<EncodeSettings>,
        mux_request: Option<media_core::MuxRequest>,
        allow_queue: bool,
        command_review: Option<Arc<command_edit::Session>>,
    ) -> Result<JobSnapshot, AppError> {
        if let Some(settings) = &encode_settings {
            files::validate_encode_request(&request, settings)?;
        } else {
            files::validate_request(&request)?;
        }
        let mut state = self.state.lock().await;
        if let Some(error) = &state.storage_error {
            return Err(error.clone());
        }
        if state.shutting_down {
            return Err(AppError::new(
                "APP_CLOSING",
                "The application is closing; new jobs cannot start.",
                None,
            ));
        }
        if !allow_queue
            && state
                .entries
                .iter()
                .any(|e| !e.snapshot.state.is_terminal())
        {
            return Err(AppError::new(
                "JOB_BUSY",
                "A job is already active. Wait for it or cancel it before starting another.",
                None,
            ));
        }
        let destination = crate::batch::destination_key(Path::new(&request.output_path))
            .unwrap_or_else(|_| crate::batch::path_key(Path::new(&request.output_path)));
        if state.entries.iter().any(|e| {
            !e.snapshot.state.is_terminal()
                && crate::batch::destination_key(Path::new(&e.snapshot.request.output_path))
                    .unwrap_or_else(|_| {
                        crate::batch::path_key(Path::new(&e.snapshot.request.output_path))
                    })
                    == destination
        }) {
            return Err(AppError::new(
                "OUTPUT_QUEUED",
                "This destination is already assigned to an unfinished job.",
                Some(request.output_path),
            ));
        }
        let mut pruned_ids = HashSet::new();
        while state.entries.len() >= MAX_HISTORY {
            let index = state
                .entries
                .iter()
                .position(|e| {
                    e.snapshot.state.is_terminal()
                        && e.snapshot.recovery.is_none()
                        && e.snapshot.standalone_recovery.is_none()
                        && e.task.as_ref().is_none_or(|task| task.is_finished())
                })
                .ok_or_else(|| {
                    AppError::new(
                        "QUEUE_FULL",
                        "The queue is full. Wait for jobs to finish before adding more.",
                        None,
                    )
                })?;
            pruned_ids.insert(state.entries.remove(index).snapshot.id);
        }
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let id = format!(
            "{}-{nonce}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        );
        let log_path = self.log_dir.join(format!("{id}.log"));
        let snapshot = JobSnapshot {
            id: id.clone(),
            state: JobState::Queued,
            request,
            mux_request,
            encode_settings,
            edited_command: None,
            recovery: None,
            standalone_recovery: None,
            input_size_bytes: None,
            output_size_bytes: None,
            encoder_progress: None,
            progress_seconds: None,
            duration_seconds: None,
            log_start_sequence: 0,
            logs: vec!["Media job queued.".into()],
            error: None,
            log_path: Some(log_path.to_string_lossy().into_owned()),
        };
        let (cancel, receiver) = watch::channel(false);
        let worker = self.clone();
        let task_id = id.clone();
        if let Some(review) = &command_review {
            review.bind_job(&id);
        }
        state.entries.push(Entry {
            command_review,
            pause: Default::default(),
            phase_before_pause: None,
            snapshot: snapshot.clone(),
            cancel,
            task: None,
        });
        if let Err(error) = self.persist(&mut state).await {
            state.entries.pop();
            return Err(error);
        }
        // Only once the pruned entries have left the saved history.
        log_retention::remove(&self.log_dir, &pruned_ids);
        let task = tokio::spawn(async move {
            worker.run_queued(task_id, receiver, log_path).await;
        });
        state.entries.last_mut().expect("registered job").task = Some(task);
        self.queue_changed.notify_waiters();
        Ok(snapshot)
    }

    async fn run_queued(&self, id: String, cancel: watch::Receiver<bool>, log_path: PathBuf) {
        let turn = async {
            loop {
                let changed = self.queue_changed.notified();
                let first = self
                    .state
                    .lock()
                    .await
                    .entries
                    .iter()
                    .find(|e| !e.snapshot.state.is_terminal())
                    .map(|e| e.snapshot.id.clone());
                if first.as_deref() == Some(&id) {
                    return self.execution.lock().await;
                }
                changed.await;
            }
        };
        let slot = tokio::select! {
            biased;
            _ = wait_cancel(cancel.clone()) => None,
            guard = turn => Some(guard),
        };
        if slot.is_some() {
            let control = self
                .state
                .lock()
                .await
                .entries
                .iter()
                .find(|entry| entry.snapshot.id == id)
                .expect("registered job")
                .pause
                .clone();
            let runner = self.clone();
            let task_id = id.clone();
            let outcome = tokio::spawn(async move {
                supervisor::with_pause(control, runner.execute(task_id, cancel, log_path)).await;
            })
            .await;
            if let Err(join_error) = outcome {
                let detail = if join_error.is_panic() {
                    "The media job stopped unexpectedly because of an internal error."
                } else {
                    "The media job task ended unexpectedly."
                };
                self.change(&id, |snapshot| {
                    if !snapshot.state.is_terminal() {
                        snapshot.state = JobState::Failed;
                        snapshot.encoder_progress = None;
                        append_log(snapshot, format!("{detail} ({join_error})"));
                        snapshot.error = Some(AppError::new("INTERNAL_ERROR", detail, None));
                    }
                })
                .await;
                if let Some(review) = self.command_review(&id).await {
                    review.finish(Some(AppError::new("INTERNAL_ERROR", detail, None)));
                }
            }
        } else {
            let storage_error = self.state.lock().await.storage_error.clone();
            self.change(&id, |snapshot| {
                if let Some(error) = storage_error {
                    snapshot.state = JobState::Failed;
                    append_log(snapshot, error.message.clone());
                    snapshot.error = Some(error);
                } else {
                    snapshot.state = if snapshot.state == JobState::Stopping {
                        JobState::Stopped
                    } else {
                        JobState::Canceled
                    };
                    append_log(
                        snapshot,
                        "Queued job stopped before starting; any saved progress was retained."
                            .into(),
                    );
                }
            })
            .await;
            if let Some(review) = self.command_review(&id).await {
                review.finish(Some(canceled()));
            }
        }
        drop(slot);
        self.queue_changed.notify_waiters();
    }

    /// Cache release is serialized with queue admission and durable recovery.
    pub async fn release_image_sequence(
        &self,
        request: media_core::ImageSequenceReleaseRequest,
        cache_root: PathBuf,
    ) -> Result<(), AppError> {
        let mut state = self.state.clone().lock_owned().await;
        state.preflights.retain(|entry| !entry.task.is_finished());
        fn references(value: &serde_json::Value, path: &str) -> bool {
            match value {
                serde_json::Value::String(value) => {
                    value == path
                        || (Path::new(value).is_absolute()
                            && std::fs::canonicalize(value).is_ok_and(|value| {
                                std::fs::canonicalize(path).is_ok_and(|target| value == target)
                            }))
                }
                serde_json::Value::Array(values) => {
                    values.iter().any(|value| references(value, path))
                }
                serde_json::Value::Object(values) => {
                    values.values().any(|value| references(value, path))
                }
                _ => false,
            }
        }
        if !state.preflights.is_empty()
            || state.entries.iter().any(|entry| {
                (!entry.snapshot.state.is_terminal()
                    || entry.snapshot.recovery.is_some()
                    || entry.snapshot.standalone_recovery.is_some())
                    && serde_json::to_value(&entry.snapshot)
                        .is_ok_and(|value| references(&value, &request.input_path))
            })
        {
            return Err(AppError::new(
                "IMAGE_SEQUENCE_BUSY",
                "This source is still used by queue admission, an active job or saved recovery.",
                Some(request.input_path),
            ));
        }
        tokio::task::spawn_blocking(move || {
            let _admission_guard = state;
            sequence::release_image_sequence(request, cache_root)
        })
        .await
        .map_err(|e| AppError::new("IMAGE_SEQUENCE_FAILED", e.to_string(), None))?
    }
    pub async fn list_jobs(&self) -> Vec<JobSnapshot> {
        self.state
            .lock()
            .await
            .entries
            .iter()
            .rev()
            .map(|e| e.snapshot.clone())
            .collect()
    }

    /// Subscription ticks only need an owned snapshot when a job changed.
    pub async fn list_jobs_if_changed(
        &self,
        previous: Option<&[JobSnapshot]>,
    ) -> Option<Vec<JobSnapshot>> {
        let state = self.state.lock().await;
        let snapshots = state.entries.iter().rev().map(|entry| &entry.snapshot);
        if previous.is_some_and(|previous| snapshots.clone().eq(previous)) {
            return None;
        }
        Some(snapshots.cloned().collect())
    }

    pub async fn list_jobs_for_completion(&self) -> Vec<CompletionJob> {
        self.state
            .lock()
            .await
            .entries
            .iter()
            .rev()
            .map(|entry| CompletionJob {
                id: entry.snapshot.id.clone(),
                state: entry.snapshot.state,
                output_path: entry.snapshot.request.output_path.clone(),
            })
            .collect()
    }

    pub async fn read_job_log(&self, id: String) -> Result<String, AppError> {
        let preferred = {
            let state = self.state.lock().await;
            let entry = state
                .entries
                .iter()
                .find(|entry| entry.snapshot.id == id)
                .ok_or_else(|| {
                    AppError::new("JOB_NOT_FOUND", "The job is no longer in history.", None)
                })?;
            entry
                .snapshot
                .log_path
                .as_deref()
                .and_then(|path| Path::new(path).file_name()?.to_str().map(str::to_owned))
        };
        let log_dir = self.log_dir.clone();
        tokio::task::spawn_blocking(move || {
            log_retention::read_tail(&log_dir, &id, preferred.as_deref()).map_err(|e| {
                AppError::new(
                    "JOB_LOG_UNAVAILABLE",
                    format!("Could not read the job log: {e}"),
                    None,
                )
            })
        })
        .await
        .map_err(|e| AppError::new("JOB_LOG_UNAVAILABLE", e.to_string(), None))?
    }

    /// Live pause is separate from stop-and-keep-progress and durable resume.
    pub async fn set_job_paused(&self, id: String, paused: bool) -> Result<JobSnapshot, AppError> {
        let mut state = self.state.lock().await;
        if let Some(error) = &state.storage_error {
            return Err(error.clone());
        }
        if state.shutting_down {
            return Err(AppError::new(
                "APP_CLOSING",
                "The application is closing; pause requests are no longer accepted.",
                None,
            ));
        }
        let entry = state
            .entries
            .iter_mut()
            .find(|entry| entry.snapshot.id == id)
            .ok_or_else(|| AppError::new("JOB_NOT_FOUND", "The job was not found.", None))?;
        if !matches!(
            entry.snapshot.state,
            JobState::Preparing | JobState::Running | JobState::Paused | JobState::Finalizing
        ) {
            return Err(AppError::new(
                "JOB_NOT_PAUSABLE",
                "Live pause is available while a media job is preparing, running, or finalizing.",
                None,
            ));
        }
        let control = entry.pause.clone();
        tokio::task::spawn_blocking(move || control.set_paused(paused))
            .await
            .map_err(|e| AppError::new("PAUSE_FAILED", e.to_string(), None))?
            .map_err(|e| AppError::new("PAUSE_FAILED", e.to_string(), None))?;
        if paused && entry.snapshot.state != JobState::Paused {
            entry.phase_before_pause = Some(entry.snapshot.state);
            entry.snapshot.state = JobState::Paused;
        } else if !paused && entry.snapshot.state == JobState::Paused {
            entry.snapshot.state = entry.phase_before_pause.take().unwrap_or(JobState::Running);
        }
        append_log(
            &mut entry.snapshot,
            if paused {
                "Paused the media job process trees. Memory and open files are retained."
            } else {
                "Continued the media job process trees."
            }
            .into(),
        );
        let snapshot = entry.snapshot.clone();
        self.persist(&mut state).await?;
        Ok(snapshot)
    }

    pub async fn cancel_job(&self, id: String) -> Result<JobSnapshot, AppError> {
        let mut state = self.state.lock().await;
        let entry = state
            .entries
            .iter_mut()
            .find(|e| e.snapshot.id == id)
            .ok_or_else(|| {
                AppError::new(
                    "JOB_NOT_FOUND",
                    "The job no longer exists in this session.",
                    None,
                )
            })?;
        // A stop that keeps progress is already under way. A cancel that
        // follows it (the UI releasing its own wait) must not discard the
        // work the stop is saving; discarding stays a separate action.
        if !entry.snapshot.state.is_terminal() && entry.snapshot.state != JobState::Stopping {
            entry.cancel.send_replace(true);
            entry.snapshot.state = JobState::Canceling;
            append_log(
                &mut entry.snapshot,
                "Cancellation requested; waiting for owned processes and temporary output cleanup."
                    .into(),
            );
        }
        let snapshot = entry.snapshot.clone();
        self.persist(&mut state).await?;
        self.queue_changed.notify_waiters();
        Ok(snapshot)
    }

    /// Cancel only the confirmed jobs that are still waiting for a worker.
    pub async fn cancel_queued_jobs(&self, ids: Vec<String>) -> Result<Vec<JobSnapshot>, AppError> {
        let ids: HashSet<_> = ids.into_iter().collect();
        let mut state = self.state.lock().await;
        if let Some(error) = &state.storage_error {
            return Err(error.clone());
        }
        let mut canceled = Vec::new();
        for entry in &mut state.entries {
            if entry.snapshot.state == JobState::Queued && ids.contains(&entry.snapshot.id) {
                entry.cancel.send_replace(true);
                entry.snapshot.state = JobState::Canceling;
                append_log(
                    &mut entry.snapshot,
                    "Canceled while waiting in the queue.".into(),
                );
                canceled.push(entry.snapshot.clone());
            }
        }
        if !canceled.is_empty() {
            self.persist(&mut state).await?;
            self.queue_changed.notify_waiters();
        }
        Ok(canceled)
    }

    /// Stops the owned worker tree while retaining verified recovery artifacts.
    pub async fn stop_job(&self, id: String) -> Result<JobSnapshot, AppError> {
        let mut state = self.state.lock().await;
        if let Some(error) = &state.storage_error {
            return Err(error.clone());
        }
        if state.shutting_down {
            return Err(AppError::new(
                "APP_CLOSING",
                "The application is closing; stop requests are no longer accepted.",
                None,
            ));
        }
        let entry = state
            .entries
            .iter_mut()
            .find(|entry| entry.snapshot.id == id)
            .ok_or_else(|| AppError::new("JOB_NOT_FOUND", "The saved job was not found.", None))?;
        if entry.snapshot.encode_settings.is_none() {
            return Err(AppError::new(
                "JOB_STOP_UNAVAILABLE",
                "Only encoding jobs can keep verified progress for resume.",
                None,
            ));
        }
        if !entry.snapshot.state.is_terminal()
            && !matches!(
                entry.snapshot.state,
                JobState::Stopping | JobState::Canceling
            )
        {
            entry.cancel.send_replace(true);
            entry.snapshot.state = JobState::Stopping;
            let can_keep_progress = entry.snapshot.recovery.is_some()
                || entry.snapshot.standalone_recovery.is_some()
                || entry
                    .snapshot
                    .encode_settings
                    .as_ref()
                    .is_some_and(|settings| {
                        settings.backend == media_core::EncodeBackend::Av1an
                            && settings.video_mode == media_core::VideoMode::Encode
                    });
            append_log(
                &mut entry.snapshot,
                if can_keep_progress {
                    "Stop requested; waiting for owned processes to exit and keeping saved encoder progress."
                } else {
                    "Stop requested; waiting for owned processes and temporary output cleanup."
                }
                .into(),
            );
        }
        let snapshot = entry.snapshot.clone();
        self.persist(&mut state).await?;
        self.queue_changed.notify_waiters();
        Ok(snapshot)
    }

    /// Resumes the immutable original job after verifying its recovery locator.
    /// Full source, tool and chunk checks happen again before the encoder starts.
    pub async fn resume_job(&self, id: String) -> Result<JobSnapshot, AppError> {
        self.resume_job_with_review(id, None).await
    }

    async fn resume_job_with_review(
        &self,
        id: String,
        command_review: Option<Arc<command_edit::Session>>,
    ) -> Result<JobSnapshot, AppError> {
        let (original, epoch) = {
            let state = self.state.lock().await;
            if let Some(error) = &state.storage_error {
                return Err(error.clone());
            }
            if state.shutting_down {
                return Err(AppError::new(
                    "APP_CLOSING",
                    "The application is closing; jobs cannot resume.",
                    None,
                ));
            }
            let entry = state
                .entries
                .iter()
                .find(|entry| entry.snapshot.id == id)
                .ok_or_else(|| {
                    AppError::new("JOB_NOT_FOUND", "The saved job was not found.", None)
                })?;
            if let Some(settings) = &entry.snapshot.encode_settings {
                encode::validate_settings(settings)?;
            }
            let backend = entry
                .snapshot
                .encode_settings
                .as_ref()
                .map(|settings| settings.backend);
            let has_recovery = match backend {
                Some(media_core::EncodeBackend::Av1an) => entry.snapshot.recovery.is_some(),
                Some(media_core::EncodeBackend::Standalone) => {
                    entry.snapshot.standalone_recovery.is_some()
                }
                None => false,
            };
            if !entry.snapshot.state.is_terminal()
                || entry.snapshot.state == JobState::Succeeded
                || !has_recovery
            {
                return Err(AppError::new(
                    "JOB_RESUME_UNAVAILABLE",
                    "This job has no verified encoder phase available to resume.",
                    None,
                ));
            }
            if entry.task.as_ref().is_some_and(|task| !task.is_finished()) {
                return Err(AppError::new(
                    "JOB_BUSY",
                    "The previous attempt is still finishing cleanup. Try Resume again when it has finished.",
                    None,
                ));
            }
            (entry.snapshot.clone(), state.submission_epoch)
        };
        if original.recovery.is_some() {
            self.validate_recovery(&id).await?;
        } else {
            let snapshot = original.clone();
            tokio::task::spawn_blocking(move || {
                let locator = snapshot.standalone_recovery.as_ref().ok_or_else(|| {
                    AppError::new(
                        "RECOVERY_INVALID",
                        "This job has no saved standalone recovery workspace.",
                        None,
                    )
                })?;
                let settings = snapshot.encode_settings.as_ref().ok_or_else(|| {
                    AppError::new("RECOVERY_INVALID", "This is not an encoding job.", None)
                })?;
                standalone_recovery::validate_locator(
                    &snapshot.id,
                    &snapshot.request,
                    settings,
                    locator,
                )
            })
            .await
            .map_err(|cause| AppError::new("RECOVERY_INVALID", cause.to_string(), None))??;
        }
        let mut state = self.state.lock().await;
        if let Some(error) = &state.storage_error {
            return Err(error.clone());
        }
        if state.shutting_down {
            return Err(AppError::new(
                "APP_CLOSING",
                "The application is closing; jobs cannot resume.",
                None,
            ));
        }
        if state.submission_epoch != epoch {
            return Err(batch_canceled());
        }
        let index = state
            .entries
            .iter()
            .position(|entry| entry.snapshot.id == id)
            .ok_or_else(|| AppError::new("JOB_NOT_FOUND", "The saved job was not found.", None))?;
        if state.entries[index].snapshot != original {
            return Err(AppError::new(
                "JOB_BUSY",
                "This job changed while resume was being checked. Review its current state.",
                None,
            ));
        }
        let destination = crate::batch::destination_key(Path::new(&original.request.output_path))?;
        if state.entries.iter().any(|entry| {
            !entry.snapshot.state.is_terminal()
                && crate::batch::destination_key(Path::new(&entry.snapshot.request.output_path))
                    .unwrap_or_else(|_| {
                        crate::batch::path_key(Path::new(&entry.snapshot.request.output_path))
                    })
                    == destination
        }) {
            return Err(AppError::new(
                "OUTPUT_QUEUED",
                "This destination is already assigned to an unfinished job.",
                Some(original.request.output_path),
            ));
        }
        let log_path = self.log_dir.join(format!("{id}.log"));
        let (cancel, receiver) = watch::channel(false);
        let mut entry = state.entries.remove(index);
        if let Some(review) = &command_review {
            review.bind_job(&id);
        }
        entry.command_review = command_review;
        entry.snapshot.state = JobState::Queued;
        entry.snapshot.error = None;
        entry.snapshot.progress_seconds = None;
        entry.snapshot.encoder_progress = None;
        entry.cancel = cancel;
        entry.task = None;
        append_log(&mut entry.snapshot, "Resume requested with the original saved settings; source, tools and completed phase artifacts will be verified before reuse.".into());
        let snapshot = entry.snapshot.clone();
        state.entries.push(entry);
        if let Err(error) = self.persist(&mut state).await {
            let mut entry = state.entries.pop().expect("reserved resume entry");
            entry.snapshot = original;
            entry.snapshot.error = Some(error.clone());
            state.entries.insert(index, entry);
            return Err(error);
        }
        let worker = self.clone();
        state
            .entries
            .last_mut()
            .expect("reserved resume entry")
            .task = Some(tokio::spawn(async move {
            worker.run_queued(id, receiver, log_path).await;
        }));
        self.queue_changed.notify_waiters();
        Ok(snapshot)
    }

    /// Discard a stopped encoder job's owned recovery files without requiring its
    /// source media or encoder installation to still be present.
    pub async fn discard_av1an_recovery(&self, id: String) -> Result<JobSnapshot, AppError> {
        let mut state = self.state.lock().await;
        if let Some(error) = &state.storage_error {
            return Err(error.clone());
        }
        if state.shutting_down {
            return Err(AppError::new(
                "APP_CLOSING",
                "The application is closing; saved progress cannot be discarded now.",
                None,
            ));
        }
        let entry = state
            .entries
            .iter()
            .find(|entry| entry.snapshot.id == id)
            .ok_or_else(|| AppError::new("JOB_NOT_FOUND", "The saved job was not found.", None))?;
        let snapshot = entry.snapshot.clone();
        let eligible = matches!(
            snapshot.state,
            JobState::Stopped | JobState::Failed | JobState::Interrupted | JobState::Canceled
        ) && snapshot.encode_settings.is_some()
            && (snapshot.recovery.is_some() || snapshot.standalone_recovery.is_some())
            && entry.task.as_ref().is_none_or(|task| task.is_finished());
        if !eligible {
            return Err(AppError::new(
                "JOB_DISCARD_UNAVAILABLE",
                "Saved encoder progress can be discarded after the unfinished job's worker exits.",
                None,
            ));
        }
        let settings = snapshot.encode_settings.as_ref().expect("encoder settings");
        // Validate and exclusively hold canonical ownership before changing
        // encoder progress; a foreign entry rejects the whole discard first.
        let canonical = source_normalization::prepare_discard(&id, &snapshot.request, settings)?;
        let source_cut =
            source_normalization::av1an_trim::prepare_discard(&id, &snapshot.request, settings)?;
        if let Some(locator) = &snapshot.recovery {
            let _ = locator;
            av1an::OwnedRecovery::open(&snapshot, false)?.discard()?;
        } else if let Some(locator) = &snapshot.standalone_recovery {
            standalone_recovery::discard(&id, &snapshot.request, settings, locator)?;
        }
        if let Some(canonical) = canonical {
            canonical.finish()?;
        }
        if let Some(source_cut) = source_cut {
            source_cut.finish()?;
        }
        let entry = state
            .entries
            .iter_mut()
            .find(|entry| entry.snapshot.id == id)
            .expect("held job manager state lock");
        entry.snapshot.recovery = None;
        entry.snapshot.standalone_recovery = None;
        append_log(
            &mut entry.snapshot,
            "Saved encoder progress and its owned canonical source were discarded.".into(),
        );
        let updated = entry.snapshot.clone();
        self.persist(&mut state).await?;
        self.queue_changed.notify_waiters();
        Ok(updated)
    }

    pub async fn cancel_all_jobs(&self) -> Result<Vec<JobSnapshot>, AppError> {
        self.command_edits.cancel_all();
        let mut state = self.state.lock().await;
        state.submission_epoch = state.submission_epoch.wrapping_add(1);
        for preflight in &state.preflights {
            preflight.cancel.send_replace(true);
        }
        for entry in &mut state.entries {
            // Jobs already stopping keep their saved progress.
            if !entry.snapshot.state.is_terminal() && entry.snapshot.state != JobState::Stopping {
                entry.cancel.send_replace(true);
                entry.snapshot.state = JobState::Canceling;
                append_log(
                    &mut entry.snapshot,
                    "Queue stopped; cancellation applies to this job and all waiting jobs.".into(),
                );
            }
        }
        self.queue_changed.notify_waiters();
        self.persist(&mut state).await?;
        Ok(state
            .entries
            .iter()
            .rev()
            .map(|e| e.snapshot.clone())
            .collect())
    }

    /// Prevents new jobs and waits for process-tree and owned-output cleanup.
    pub async fn shutdown(&self) {
        self.command_edits.cancel_all();
        self.command_edits.shutdown().await;
        let tasks = {
            let mut state = self.state.lock().await;
            state.shutting_down = true;
            let mut tasks = state
                .entries
                .iter_mut()
                .filter_map(|e| {
                    if !e.snapshot.state.is_terminal() {
                        e.cancel.send_replace(true);
                        // A started encode ends as Stopped, so its card says
                        // whether verified progress was kept for Resume.
                        // Queued work and copy jobs are canceled.
                        let started_encode =
                            e.snapshot.encode_settings.as_ref().is_some_and(|settings| {
                                settings.video_mode == media_core::VideoMode::Encode
                            }) && !matches!(
                                e.snapshot.state,
                                JobState::Queued | JobState::Canceling
                            );
                        if started_encode {
                            if e.snapshot.state != JobState::Stopping {
                                append_log(
                                    &mut e.snapshot,
                                    "The application is closing; stopping this encode.".into(),
                                );
                            }
                            e.snapshot.state = JobState::Stopping;
                        } else if e.snapshot.state != JobState::Stopping {
                            e.snapshot.state = JobState::Canceling;
                        }
                    }
                    e.task.take()
                })
                .collect::<Vec<_>>();
            for preflight in state.preflights.drain(..) {
                preflight.cancel.send_replace(true);
                tasks.push(preflight.task);
            }
            let _ = self.persist(&mut state).await;
            self.queue_changed.notify_waiters();
            tasks
        };
        for task in tasks {
            let _ = task.await;
        }
        supervisor::shutdown_console_presentations().await;
    }

    async fn change(&self, id: &str, update: impl FnOnce(&mut JobSnapshot)) {
        self.change_entry(id, |entry| update(&mut entry.snapshot))
            .await;
    }

    async fn change_entry(&self, id: &str, update: impl FnOnce(&mut Entry)) {
        let mut state = self.state.lock().await;
        if let Some(entry) = state.entries.iter_mut().find(|e| e.snapshot.id == id) {
            let before = entry.snapshot.state;
            let recovery_before = entry.snapshot.recovery.clone();
            let standalone_before = entry.snapshot.standalone_recovery.clone();
            update(entry);
            if entry.snapshot.state != before
                || entry.snapshot.recovery != recovery_before
                || entry.snapshot.standalone_recovery != standalone_before
                || entry.snapshot.state.is_terminal()
            {
                let _ = self.persist(&mut state).await;
                self.queue_changed.notify_waiters();
            }
        }
    }

    async fn phase(&self, id: &str, phase: JobState, message: &str) {
        self.change_entry(id, |entry| {
            entry.set_active_phase(phase);
            append_log(&mut entry.snapshot, message.into());
        })
        .await;
    }

    async fn phase_with_fresh_progress(&self, id: &str, phase: JobState, message: &str) {
        self.change_entry(id, |entry| {
            entry.set_active_phase(phase);
            entry.snapshot.progress_seconds = None;
            append_log(&mut entry.snapshot, message.into());
        })
        .await;
    }

    async fn execute(&self, id: String, cancel: watch::Receiver<bool>, log_path: PathBuf) {
        let command_review = self.command_review(&id).await;
        let snapshot = {
            let state = self.state.lock().await;
            state
                .entries
                .iter()
                .find(|e| e.snapshot.id == id)
                .expect("registered job")
                .snapshot
                .clone()
        };
        let input_paths = snapshot
            .mux_request
            .as_ref()
            .map(|mapping| {
                mapping
                    .sources
                    .iter()
                    .map(|source| PathBuf::from(&source.input_path))
                    .collect()
            })
            .unwrap_or_else(|| vec![PathBuf::from(&snapshot.request.input_path)]);
        let input_size = observed_input_bytes(input_paths);
        self.change(&id, |snapshot| {
            snapshot.input_size_bytes = input_size;
            snapshot.output_size_bytes = None;
        })
        .await;
        let request = snapshot.request;
        let mut temporary = None;
        let mut scratch = Vec::new();
        // Publication needs a hard link beside the destination. A volume that
        // cannot make one must fail here, not after the encode.
        let publishable = {
            let output = PathBuf::from(snapshot.mux_request.as_ref().map_or_else(
                || request.output_path.clone(),
                |mapping| mapping.output_path.clone(),
            ));
            let probe_id = id.clone();
            tokio::task::spawn_blocking(move || {
                // The job's own destination checks report a missing folder.
                if output.file_name().is_some() && output.parent().is_some_and(Path::is_dir) {
                    Temporary::check_publishable(&output, &probe_id)
                } else {
                    Ok(())
                }
            })
            .await
            .unwrap_or_else(|cause| {
                Err(AppError::new(
                    "OUTPUT_CREATE_FAILED",
                    cause.to_string(),
                    None,
                ))
            })
        };
        let result = if let Err(error) = publishable {
            Err(error)
        } else if let Some(mapping) = snapshot.mux_request {
            self.mux(
                &id,
                &mapping,
                &cancel,
                &log_path,
                &mut temporary,
                &mut scratch,
            )
            .await
        } else if let Some(settings) = snapshot.encode_settings {
            self.encode(
                &id,
                &request,
                &settings,
                &cancel,
                &log_path,
                &mut temporary,
                &mut scratch,
            )
            .await
        } else {
            self.remux(
                &id,
                &request,
                &cancel,
                &log_path,
                &mut temporary,
                &mut scratch,
            )
            .await
        };
        let cleanup_errors: Vec<_> = temporary
            .iter_mut()
            .chain(scratch.iter_mut())
            .filter_map(|temp| temp.cleanup().err())
            .collect();
        let result = if result.is_err() {
            if let Some(review) = &command_review {
                match self.discard_unconfirmed_command(&id, review).await {
                    Ok(()) => result,
                    Err(error) => Err(error),
                }
            } else {
                let saved = self
                    .list_jobs()
                    .await
                    .into_iter()
                    .find(|snapshot| snapshot.id == id);
                if let Some(saved) = saved {
                    match tokio::task::spawn_blocking(move || {
                        av1an::restore_interrupted_source_cut(&saved)
                    })
                    .await
                    {
                        Ok(Ok(Some((settings, command, recovery)))) => {
                            self.change(&id,|snapshot|{snapshot.encode_settings=Some(settings);snapshot.edited_command=command;snapshot.recovery=Some(recovery);append_log(snapshot,"Uncommitted source preparation was canceled or failed; the prior decoder slot, recipe and completed work were restored.".into());}).await;
                            result
                        }
                        Ok(Ok(None)) => result,
                        Ok(Err(error)) => Err(error),
                        Err(error) => {
                            Err(AppError::new("RECOVERY_INVALID", error.to_string(), None))
                        }
                    }
                } else {
                    result
                }
            }
        } else {
            result
        };
        let saved_log = tokio::fs::metadata(&log_path).await.is_ok();
        let command_error = result.as_ref().err().cloned();
        // Storage-triggered cancellation is a failure, not a successful user
        // stop. Keep its diagnostic visible even when token cancellation wins.
        let result = match result {
            Err(error) if error.code == "JOB_CANCELED" => Err(self
                .state
                .lock()
                .await
                .storage_error
                .clone()
                .unwrap_or(error)),
            other => other,
        };
        self.change(&id, |snapshot| {
            if saved_log {
                snapshot.log_path = Some(log_path.to_string_lossy().into_owned());
            }
            // A successful publication already transitioned under the cancel lock.
            if let Err(error) = result {
                snapshot.encoder_progress = None;
                snapshot.state = if error.code == "JOB_CANCELED" {
                    if snapshot.state == JobState::Stopping {
                        JobState::Stopped
                    } else {
                        JobState::Canceled
                    }
                } else {
                    JobState::Failed
                };
                append_log(snapshot, error.message.clone());
                if snapshot.state == JobState::Stopped {
                    append_log(snapshot, if snapshot.recovery.is_some() || snapshot.standalone_recovery.is_some() {
                        "Stopped. Saved verified encoder progress is available for explicit resume.".into()
                    } else {
                        "Stopped before resumable work was created; start a new job to encode this source.".into()
                    });
                }
                snapshot.error = if matches!(snapshot.state, JobState::Canceled | JobState::Stopped) {
                    None
                } else {
                    Some(error)
                };
            }
            for error in cleanup_errors {
                append_log(
                    snapshot,
                    error.path.as_ref().map_or_else(
                        || error.message.clone(),
                        |path| {
                            format!(
                                "{} Retained temporary pathname: {path}",
                                error.message
                            )
                        },
                    ),
                );
                snapshot.error = Some(error);
                if snapshot.state != JobState::Succeeded {
                    snapshot.state = JobState::Failed;
                }
            }
        })
        .await;
        if let Some(review) = command_review {
            review.finish(command_error);
            let mut state = self.state.lock().await;
            if let Some(entry) = state
                .entries
                .iter_mut()
                .find(|entry| entry.snapshot.id == id)
            {
                entry.command_review = None;
            }
        }
    }

    async fn remux(
        &self,
        id: &str,
        request: &RemuxRequest,
        cancel: &watch::Receiver<bool>,
        log_path: &Path,
        temporary: &mut Option<Temporary>,
        scratch: &mut Vec<Temporary>,
    ) -> Result<(), AppError> {
        check_cancel(cancel)?;
        self.phase(
            id,
            JobState::Preparing,
            "Checking the source, selected tracks, tools, and output destination.",
        )
        .await;
        let input = PathBuf::from(&request.input_path);
        let owned_request = request.clone();
        let (source, output) = tokio::task::spawn_blocking(move || {
            let source = Source::open(&input)?;
            let output = files::output_path(&owned_request, &source)?;
            Ok::<_, AppError>((source, output))
        })
        .await
        .map_err(|e| AppError::new("PREFLIGHT_FAILED", e.to_string(), None))??;
        check_cancel(cancel)?;
        let ffmpeg = discover("ffmpeg", cancel).await?;
        let ffprobe = discover("ffprobe", cancel).await?;
        let document = probe(
            &ffprobe,
            &source.path,
            cancel,
            Some(&request.stream_indices),
        )
        .await?;
        let selected = document.selected(&request.stream_indices)?;
        container::preflight(&output, &document, &selected, None)?;
        let duration = document.selected_duration(&selected);
        source.verify()?;
        check_cancel(cancel)?;
        self.change(id, |snapshot| snapshot.duration_seconds = duration)
            .await;
        tokio::fs::create_dir_all(self.log_dir.as_ref())
            .await
            .map_err(|e| files::error("LOG_CREATE_FAILED", e.to_string(), self.log_dir.as_ref()))?;
        check_cancel(cancel)?;
        *temporary = Some(Temporary::create_extension(
            &output,
            id,
            container::staging_format(&selected, None).extension(),
        )?);
        let temp = temporary.as_ref().expect("created temporary");
        let spec = CommandSpec {
            executable: ffmpeg,
            args: remux_arguments(&source.path, &temp.path, &selected),
            cwd: None,
        };
        self.phase(
            id,
            JobState::Running,
            "Copying selected tracks into the temporary Matroska output.",
        )
        .await;
        let (sender, mut receiver) = mpsc::channel(256);
        let observer = self.clone();
        let event_id = id.to_owned();
        let event_task = tokio::spawn(async move {
            while let Some(event) = receiver.recv().await {
                observer
                    .change(&event_id, |snapshot| match event {
                        ProcessEvent::Stdout(line) => {
                            if let Some(seconds) = progress_seconds(&line) {
                                snapshot.progress_seconds = Some(seconds);
                            }
                        }
                        ProcessEvent::Stderr(line) => append_log(snapshot, line),
                    })
                    .await;
            }
        });
        let result = supervisor::run(
            &spec,
            cancel.clone(),
            sender,
            log_path,
            Duration::from_secs(24 * 60 * 60),
        )
        .await;
        let _ = event_task.await;
        if tokio::fs::metadata(log_path).await.is_ok() {
            self.change(id, |snapshot| {
                snapshot.log_path = Some(log_path.to_string_lossy().into_owned());
            })
            .await;
        }
        let result = result.map_err(|e| process_error(e, &source.path))?;
        check_cancel(cancel)?;
        if !result.status.success() {
            return Err(files::error(
                "REMUX_FAILED",
                format!(
                    "FFmpeg failed ({}). The source and existing destinations were preserved; see the job log.",
                    result.status
                ),
                &source.path,
            ));
        }
        self.phase(
            id,
            JobState::Finalizing,
            "Checking output streams, metadata, chapters, and duration before publication.",
        )
        .await;
        temp.flush_nonempty_async().await?;
        let mut artifact = probe(&ffprobe, &temp.path, cancel, None).await?;
        let (expected, converted_subtitles) =
            container::normalize_staging(&document, &request.stream_indices, &mut artifact, None)?;
        metadata::verify_container(
            &expected,
            &expected.selected(&request.stream_indices)?,
            &artifact,
            &converted_subtitles,
        )?;
        source.verify()?;
        check_cancel(cancel)?;
        self.finalize(id, cancel, &source, None, temp, &output, None, scratch)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn finalize(
        &self,
        id: &str,
        cancel: &watch::Receiver<bool>,
        source: &Source,
        external: Option<&external_tracks::ExternalTracks>,
        temporary: &Temporary,
        output: &Path,
        cadence: Option<container::Cadence<'_>>,
        scratch: &mut Vec<Temporary>,
    ) -> Result<(), AppError> {
        Box::pin(self.finalize_inner(
            id,
            cancel,
            source,
            external,
            temporary,
            output,
            cadence.map_or(
                container::Verification::Remux,
                container::Verification::Encode,
            ),
            scratch,
        ))
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn finalize_edited_encode(
        &self,
        id: &str,
        cancel: &watch::Receiver<bool>,
        source: &Source,
        external: &external_tracks::ExternalTracks,
        temporary: &Temporary,
        output: &Path,
        scratch: &mut Vec<Temporary>,
    ) -> Result<(), AppError> {
        Box::pin(self.finalize_inner(
            id,
            cancel,
            source,
            Some(external),
            temporary,
            output,
            container::Verification::EditedEncode,
            scratch,
        ))
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn finalize_inner(
        &self,
        id: &str,
        cancel: &watch::Receiver<bool>,
        source: &Source,
        external: Option<&external_tracks::ExternalTracks>,
        temporary: &Temporary,
        output: &Path,
        verification: container::Verification<'_>,
        scratch: &mut Vec<Temporary>,
    ) -> Result<(), AppError> {
        // Cancellation and publication share a single commit lock: a cancel
        // accepted before this point cannot publish an output; after publication
        // the job is succeeded and cancellation is a no-op.
        let faststart = self
            .state
            .lock()
            .await
            .entries
            .iter()
            .find(|entry| entry.snapshot.id == id)
            .and_then(|entry| entry.snapshot.encode_settings.as_ref())
            .and_then(|settings| settings.encoding_preferences)
            .is_some_and(|preferences| preferences.mp4_faststart);
        let timecode = external.and_then(external_tracks::ExternalTracks::timecode);
        let converted = encode::boxed(|| {
            container::prepare(
                temporary,
                output,
                id,
                cancel,
                verification,
                timecode,
                faststart,
                scratch,
            )
        })
        .await?;
        let repacked = converted.is_some();
        let temporary = converted
            .as_ref()
            .map_or(temporary, |prepared| prepared.artifact);
        if let Some(clock) = verification.cadence() {
            self.phase(
                id,
                JobState::Finalizing,
                "Checking the finished video count and planned streams.",
            )
            .await;
            let ffprobe = discover("ffprobe", cancel).await?;
            let mut kinds = clock.expected_kinds.to_vec();
            if repacked && timecode.is_some() {
                kinds.push("data");
            }
            let mux_video_packets = converted
                .as_ref()
                .map_or(clock.mux_video_packets, |prepared| {
                    prepared.mux_video_packets
                });
            let count = output_counts::verify(
                &ffprobe,
                &temporary.path,
                &kinds,
                clock,
                mux_video_packets,
                cancel,
            )
            .await?;
            self.change(id, |snapshot| {
                append_log(
                    snapshot,
                    format!(
                        "Output check: {} and {} planned {}.",
                        count.summary(clock.frames),
                        kinds.len(),
                        if kinds.len() == 1 {
                            "stream"
                        } else {
                            "streams"
                        },
                    ),
                );
            })
            .await;
            if let Some(receipt) = clock.source_iso {
                receipt.verify(temporary, cancel).await?;
            }
        } else if matches!(verification, container::Verification::EditedEncode) {
            let ffprobe = discover("ffprobe", cancel).await?;
            self.verify_edited_encode_output(id, &ffprobe, temporary, cancel)
                .await?;
        }
        self.publish_verified(id, cancel, source, external, temporary, output)
            .await
    }

    /// Publish an already-final, fully verified source command output without
    /// remuxing it through a second FFmpeg process and changing its packet clock.
    async fn publish_verified(
        &self,
        id: &str,
        cancel: &watch::Receiver<bool>,
        source: &Source,
        external: Option<&external_tracks::ExternalTracks>,
        temporary: &Temporary,
        output: &Path,
    ) -> Result<(), AppError> {
        let mut state = self.state.lock().await;
        check_cancel(cancel)?;
        source.verify()?;
        if let Some(external) = external {
            external.verify()?;
        }
        let output_size = std::fs::metadata(&temporary.path)
            .ok()
            .filter(|metadata| metadata.is_file())
            .map(|metadata| metadata.len().to_string());
        temporary.publish(output)?;
        if let Some(entry) = state.entries.iter_mut().find(|e| e.snapshot.id == id) {
            entry.snapshot.state = JobState::Succeeded;
            entry.snapshot.encoder_progress = None;
            entry.snapshot.output_size_bytes = output_size;
            entry.snapshot.progress_seconds = entry.snapshot.duration_seconds;
            append_log(
                &mut entry.snapshot,
                "Verified output published. The source was preserved.".into(),
            );
        }
        // Publication is already committed; a history-write error is reported
        // on the successful job and must not relabel or delete its output.
        let _ = self.persist(&mut state).await;
        Ok(())
    }
}

fn observed_input_bytes(paths: Vec<PathBuf>) -> Option<String> {
    let mut seen = std::collections::BTreeSet::new();
    let mut total = 0_u64;
    for path in paths {
        let path = std::fs::canonicalize(path).ok()?;
        if seen.insert(path.clone()) {
            if let Some(original_bytes) = sequence::original_size(&path).ok()? {
                total = total.checked_add(original_bytes)?;
                continue;
            }
            let metadata = std::fs::metadata(path).ok()?;
            if !metadata.is_file() {
                return None;
            }
            total = total.checked_add(metadata.len())?;
        }
    }
    Some(total.to_string())
}

async fn wait_cancel(mut cancel: watch::Receiver<bool>) {
    loop {
        if *cancel.borrow_and_update() {
            return;
        }
        if cancel.changed().await.is_err() {
            return;
        }
    }
}

fn append_log(snapshot: &mut JobSnapshot, line: String) {
    if line.trim().is_empty() {
        return;
    }
    if snapshot.logs.len() >= MAX_LOG_LINES {
        snapshot.logs.remove(0);
        snapshot.log_start_sequence = snapshot.log_start_sequence.saturating_add(1);
    }
    snapshot.logs.push(line.chars().take(2000).collect());
}

async fn discover(name: &str, cancel: &watch::Receiver<bool>) -> Result<PathBuf, AppError> {
    let names = [name];
    discover_tool(name, cancel, find_executable(&names)).await
}

async fn discover_tool<T>(
    name: &str,
    cancel: &watch::Receiver<bool>,
    find: impl std::future::Future<Output = Result<Option<T>, String>>,
) -> Result<T, AppError> {
    check_cancel(cancel)?;
    let result = tokio::select! {
        biased;
        _ = supervisor::cancelled(cancel.clone()) => return Err(canceled()),
        result = find => result,
    }
    .map_err(|e| AppError::new("TOOL_DISCOVERY_FAILED", e, None))?;
    check_cancel(cancel)?;
    result.ok_or_else(|| {
        AppError::new(
            "TOOL_MISSING",
            format!(
                "{name} was not found on PATH. Install FFmpeg with FFprobe and restart jesses."
            ),
            None,
        )
    })
}

async fn discover_video_encoder(
    encoder: media_core::VideoEncoder,
    cancel: &watch::Receiver<bool>,
) -> Result<PathBuf, AppError> {
    let found = tokio::select! {
        biased;
        _ = supervisor::cancelled(cancel.clone()) => return Err(canceled()),
        result = crate::discovery::find_video_encoder(encoder) => result,
    }
    .map_err(|error| AppError::new("TOOL_DISCOVERY_FAILED", error, None))?;
    found.ok_or_else(|| {
        AppError::new(
            "TOOL_MISSING",
            format!(
                "{} was not found. Check its separate entry in Tools.",
                encoder.name()
            ),
            None,
        )
    })
}

/// Inspect container headers only. Packet counts and decoded-frame validation
/// remain part of execution, where they are cancelable and visibly Preparing.
async fn inspect_encode_source(
    input: &BatchEncodeInput,
    settings: &EncodeSettings,
    cancel: &watch::Receiver<bool>,
) -> Result<media_core::MediaFile, AppError> {
    check_cancel(cancel)?;
    let path = PathBuf::from(&input.input_path);
    let canonical = tokio::fs::canonicalize(&path).await.map_err(|error| {
        files::error(
            if error.kind() == std::io::ErrorKind::NotFound {
                "FILE_NOT_FOUND"
            } else {
                "FILE_UNREADABLE"
            },
            error.to_string(),
            &path,
        )
    })?;
    let source = tokio::task::spawn_blocking(move || Source::open(&canonical))
        .await
        .map_err(|e| files::error("FILE_UNREADABLE", e.to_string(), &path))??;
    if settings.backend == media_core::EncodeBackend::Av1an && sequence::is_sequence(&source.path) {
        return Err(AppError::new(
            "IMAGE_SEQUENCE_UNSUPPORTED",
            "AV1AN cannot use an image sequence source. Use Quick Convert, as in Nmkoder.",
            Some(input.input_path.clone()),
        ));
    }
    let executable = discover("ffprobe", cancel).await?;
    let args = [
        "-v",
        "error",
        "-protocol_whitelist",
        "file",
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
        "-i",
    ]
    .into_iter()
    .map(OsString::from)
    .chain(std::iter::once(source.path.as_os_str().to_owned()))
    .collect();
    let output = supervisor::run_capture(
        &CommandSpec {
            executable,
            args,
            cwd: None,
        },
        cancel.clone(),
        2 * 1024 * 1024,
        Duration::from_secs(30),
    )
    .await
    .map_err(|e| process_error(e, &source.path))?;
    check_cancel(cancel)?;
    if !output.status.success() {
        return Err(files::error(
            "PROBE_FAILED",
            format!(
                "FFprobe could not inspect this source: {}",
                String::from_utf8_lossy(&output.stderr)
                    .chars()
                    .take(600)
                    .collect::<String>()
            ),
            &source.path,
        ));
    }
    validate_encode_preview(&output.stdout, input, settings).map_err(|mut error| {
        error.path = Some(source.path.to_string_lossy().into_owned());
        error
    })?;
    source.verify()?;
    let size = tokio::fs::metadata(&source.path)
        .await
        .map_err(|e| files::error("FILE_UNREADABLE", e.to_string(), &source.path))?
        .len();
    let canonical = source
        .path
        .to_str()
        .ok_or_else(|| {
            files::error(
                "INVALID_INPUT",
                "The source path cannot be represented as Unicode.",
                &source.path,
            )
        })?
        .to_owned();
    let mut media = crate::probe::parse_probe(
        &output.stdout,
        canonical,
        source
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        size,
    )?;
    sequence::decorate(&mut media)?;
    Ok(media)
}

fn validate_encode_preview(
    bytes: &[u8],
    input: &BatchEncodeInput,
    settings: &EncodeSettings,
) -> Result<(), AppError> {
    let mut document: Document = serde_json::from_slice(bytes).map_err(|_| {
        AppError::new(
            "PROBE_INVALID_RESPONSE",
            "FFprobe returned unreadable media metadata.",
            None,
        )
    })?;
    let settings = EncodeSettings {
        video_stream_index: input.video_stream_index,
        ..settings.clone()
    };
    let effective = if settings.video_mode == media_core::VideoMode::Encode {
        source_normalization::preview_document(&mut document, &settings)?
    } else {
        settings.clone()
    };
    let settings = &effective;
    let selected = document.selected(&input.stream_indices)?;
    if settings.video_mode != media_core::VideoMode::Encode {
        conversion::validate_settings(settings)?;
        audio::validate_selection(&selected, settings)?;
        if settings.video_mode == media_core::VideoMode::Drop
            && selected
                .iter()
                .any(|stream| stream.codec_type.as_deref() == Some("video"))
        {
            return Err(AppError::new(
                "STREAM_SELECTION_INVALID",
                "Audio-only conversion requires deselected video tracks.",
                None,
            ));
        }
        return Ok(());
    }
    let videos: Vec<_> = selected
        .iter()
        .filter(|stream| stream.codec_type.as_deref() == Some("video"))
        .collect();
    if videos.len() != 1 || videos[0].index != input.video_stream_index {
        return Err(AppError::new(
            "STREAM_SELECTION_INVALID",
            "Select exactly one video stream matching the video chosen for encoding.",
            None,
        ));
    }
    let plan = encode_plan::Plan::build(
        &document,
        &selected,
        &EncodeSettings {
            video_stream_index: input.video_stream_index,
            ..settings.clone()
        },
    )?;
    if settings.backend == media_core::EncodeBackend::Av1an {
        av1an::validate_input(&document, &plan)?;
    }
    Ok(())
}

async fn probe(
    executable: &Path,
    path: &Path,
    cancel: &watch::Receiver<bool>,
    selected: Option<&[u32]>,
) -> Result<Document, AppError> {
    probe_with(executable, path, cancel, selected, true).await
}

/// Stream headers without the whole-file packet count. Subtitle first-packet
/// times need a count and are not read; a video stream that declares no start
/// still gets its first packet time, because planning reads it.
async fn probe_headers(
    executable: &Path,
    path: &Path,
    cancel: &watch::Receiver<bool>,
    selected: Option<&[u32]>,
) -> Result<Document, AppError> {
    probe_with(executable, path, cancel, selected, false).await
}

fn probe_args(count_packets: bool) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "-v",
        "error",
        "-protocol_whitelist",
        "file",
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
        "-show_chapters",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    if count_packets {
        args.push("-count_packets".into());
    }
    args.extend(["-show_data_hash", "sha256", "-i"].map(OsString::from));
    args
}

async fn probe_with(
    executable: &Path,
    path: &Path,
    cancel: &watch::Receiver<bool>,
    selected: Option<&[u32]>,
    count_packets: bool,
) -> Result<Document, AppError> {
    check_cancel(cancel)?;
    let mut args = probe_args(count_packets);
    args.push(path.as_os_str().to_owned());
    let output = supervisor::run_capture(
        &CommandSpec {
            executable: executable.to_owned(),
            args,
            cwd: None,
        },
        cancel.clone(),
        4 * 1024 * 1024,
        Duration::from_secs(5 * 60),
    )
    .await
    .map_err(|e| process_error(e, path))?;
    check_cancel(cancel)?;
    if !output.status.success() {
        let detail: String = String::from_utf8_lossy(&output.stderr)
            .trim()
            .chars()
            .take(600)
            .collect();
        return Err(files::error(
            "PROBE_FAILED",
            format!("FFprobe could not validate the media: {detail}"),
            path,
        ));
    }
    let mut document: Document = serde_json::from_slice(&output.stdout).map_err(|_| {
        files::error(
            "PROBE_INVALID_RESPONSE",
            "FFprobe returned unreadable metadata.",
            path,
        )
    })?;
    // A Matroska subtitle header may report the container start rather than the
    // first cue. Compare actual packet starts so remuxing cannot create a false
    // synchronization failure or conceal a real cue offset. Some valid H.264
    // streams omit the start header entirely; require an actual packet timestamp
    // in that case rather than assuming zero or rejecting a valid timeline.
    for stream in &mut document.streams {
        if stream.codec_type.as_deref() == Some("data")
            && selected.is_some_and(|indices| indices.contains(&stream.index))
        {
            let timeline = Box::pin(mux::packet_timeline(executable, path, stream.index, cancel))
                .await?
                .ok_or_else(|| {
                    files::error(
                        "STREAM_SELECTION_INVALID",
                        "Selected data has no timed packets to preserve.",
                        path,
                    )
                })?;
            stream.packet_start_time = Some(timeline.min_pts);
            stream.duration = Some(timeline.max_end.to_string());
        }
        let video_without_start =
            stream.codec_type.as_deref() == Some("video") && stream.start_time.is_none();
        let has_packets = stream
            .nb_read_packets
            .as_deref()
            .and_then(|n| n.parse::<u64>().ok())
            .is_some_and(|n| n > 0);
        if (stream.codec_type.as_deref() == Some("subtitle") || video_without_start)
            && selected.is_none_or(|indices| indices.contains(&stream.index))
            && (has_packets || (!count_packets && video_without_start))
        {
            stream.packet_start_time =
                Some(first_packet_start(executable, path, stream.index, cancel).await?);
        }
    }
    Ok(document)
}

async fn first_packet_start(
    executable: &Path,
    path: &Path,
    index: u32,
    cancel: &watch::Receiver<bool>,
) -> Result<f64, AppError> {
    let packets = probe_first_packets(executable, path, Some(index), 1, cancel).await?;
    packets
        .first()
        .and_then(|packet| packet.start())
        .ok_or_else(|| invalid_first_packet(path))
}

#[derive(serde::Deserialize)]
struct FirstPacket {
    stream_index: u32,
    pts_time: Option<String>,
}

impl FirstPacket {
    fn start(&self) -> Option<f64> {
        self.pts_time
            .as_deref()?
            .parse::<f64>()
            .ok()
            .filter(|pts| pts.is_finite())
    }
}

fn invalid_first_packet(path: &Path) -> AppError {
    files::error(
        "PROBE_INVALID_RESPONSE",
        "The first selected packet timestamp could not be validated.",
        path,
    )
}

async fn probe_first_packets(
    executable: &Path,
    path: &Path,
    index: Option<u32>,
    limit: u32,
    cancel: &watch::Receiver<bool>,
) -> Result<Vec<FirstPacket>, AppError> {
    check_cancel(cancel)?;
    let mut args = ["-v", "error", "-protocol_whitelist", "file"]
        .map(OsString::from)
        .to_vec();
    if let Some(index) = index {
        args.extend(["-select_streams".into(), index.to_string().into()]);
    }
    args.extend(
        [
            "-read_intervals",
            &format!("%+#{limit}"),
            "-show_packets",
            "-show_entries",
            "packet=stream_index,pts_time:packet_side_data=",
            "-of",
            "json",
            "-i",
        ]
        .map(OsString::from),
    );
    args.push(path.as_os_str().to_owned());
    let result = supervisor::run_capture(
        &CommandSpec {
            executable: executable.to_owned(),
            args,
            cwd: None,
        },
        cancel.clone(),
        limit as usize * 224 + 4096,
        Duration::from_secs(5 * 60),
    )
    .await
    .map_err(|e| process_error(e, path))?;
    check_cancel(cancel)?;
    #[derive(serde::Deserialize)]
    struct Packets {
        packets: Vec<FirstPacket>,
    }
    let packets = serde_json::from_slice::<Packets>(&result.stdout)
        .map_err(|_| invalid_first_packet(path))?
        .packets;
    if !result.status.success()
        || !result.stderr.is_empty()
        || packets.len() > limit as usize
        || index.is_some_and(|index| packets.iter().any(|packet| packet.stream_index != index))
    {
        return Err(invalid_first_packet(path));
    }
    Ok(packets)
}

fn remux_arguments(input: &Path, output: &Path, selected: &[&metadata::Stream]) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "-hide_banner",
        "-nostdin",
        "-loglevel",
        "warning",
        "-nostats",
        "-progress",
        "pipe:1",
        "-protocol_whitelist",
        "file",
        "-i",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    args.push(input.as_os_str().to_owned());
    for stream in selected {
        args.extend([
            OsString::from("-map"),
            OsString::from(format!("0:{}", stream.index)),
        ]);
    }
    args.extend(
        ["-map_metadata", "0", "-map_chapters", "0", "-c", "copy"]
            .into_iter()
            .map(OsString::from),
    );
    for (index, stream) in selected.iter().enumerate() {
        let disposition = stream
            .disposition
            .iter()
            .filter(|(_, enabled)| **enabled != 0)
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>()
            .join("+");
        args.extend([
            OsString::from(format!("-disposition:{index}")),
            OsString::from(if disposition.is_empty() {
                "0"
            } else {
                &disposition
            }),
        ]);
    }
    // -y is confined to the uniquely reserved owned temporary sibling. The user
    // destination is never passed to FFmpeg and is published without clobbering.
    container::append_staging_format(&mut args, selected, None);
    args.push(output.as_os_str().to_owned());
    args
}

fn progress_seconds(line: &str) -> Option<f64> {
    let seconds = line
        .strip_prefix("out_time_us=")?
        .trim()
        .parse::<f64>()
        .ok()?
        / 1_000_000.0;
    (seconds.is_finite() && seconds >= 0.0).then_some(seconds)
}

/// Query the installed build's bounded, application-qualified scalar catalog.
pub async fn get_encoder_parameters(
    encoder: media_core::VideoEncoder,
    backend: media_core::EncodeBackend,
    cancel: watch::Receiver<bool>,
) -> Result<media_core::EncoderParameterCatalog, AppError> {
    parameters::catalog(encoder, backend, cancel).await
}

pub(crate) fn validate_imported_settings(
    settings: &media_core::EncodeSettings,
) -> Result<(), media_core::AppError> {
    encode_plan::validate_settings(settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn job_log_subscription_detects_identical_tail_rollover_and_progress() {
        let manager = JobManager::new(PathBuf::new());
        let initial = manager.list_jobs_if_changed(None).await.unwrap();
        assert!(initial.is_empty());
        assert!(manager.list_jobs_if_changed(Some(&initial)).await.is_none());

        let mut snapshot: JobSnapshot = serde_json::from_value(serde_json::json!({
            "id": "active", "state": "running", "logs": [],
            "request": {"inputPath": "a.mkv", "outputPath": "b.mkv", "streamIndices": []}
        }))
        .unwrap();
        snapshot.logs = vec!["repeated warning".into(); MAX_LOG_LINES];
        let (cancel, _) = watch::channel(false);
        manager.state.lock().await.entries.push(Entry {
            command_review: None,
            pause: Default::default(),
            phase_before_pause: None,
            snapshot,
            cancel,
            task: None,
        });
        let before = manager.list_jobs_if_changed(Some(&initial)).await.unwrap();
        manager
            .change("active", |snapshot| {
                append_log(snapshot, "repeated warning".into());
            })
            .await;
        let rolled = manager.list_jobs_if_changed(Some(&before)).await.unwrap();
        assert_eq!(rolled[0].logs, before[0].logs);
        assert_eq!(
            rolled[0].log_start_sequence,
            before[0].log_start_sequence + 1
        );
        assert!(manager.list_jobs_if_changed(Some(&rolled)).await.is_none());

        manager
            .change("active", |snapshot| snapshot.progress_seconds = Some(2.0))
            .await;
        let progressed = manager.list_jobs_if_changed(Some(&rolled)).await.unwrap();
        assert_eq!(progressed[0].progress_seconds, Some(2.0));
        assert_eq!(
            progressed[0].log_start_sequence,
            rolled[0].log_start_sequence
        );
    }

    #[test]
    fn probe_args_count_packets_only_when_asked() {
        let counted = probe_args(true);
        let headers = probe_args(false);
        for args in [&counted, &headers] {
            for flag in [
                "-show_streams",
                "-show_format",
                "-show_chapters",
                "-show_data_hash",
            ] {
                assert!(args.iter().any(|arg| arg == flag), "{flag}");
            }
        }
        assert!(counted.iter().any(|arg| arg == "-count_packets"));
        assert!(!headers.iter().any(|arg| arg == "-count_packets"));
    }

    #[tokio::test]
    #[ignore = "requires installed FFmpeg and FFprobe"]
    async fn subtitle_start_uses_the_first_selected_packet_after_earlier_media_packets() {
        let nonce = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "jesses-subtitle-start-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir(&dir).unwrap();
        let input = dir.join("delayed subtitle.mkv");
        let subtitles = dir.join("cues.srt");
        let late = dir.join("late.srt");
        std::fs::write(&subtitles, b"1\n00:00:00,740 --> 00:00:01,900\nLater cue\n").unwrap();
        std::fs::write(&late, b"1\n00:00:10,500 --> 00:00:11,000\nVery late cue\n").unwrap();
        let (_sender, cancel) = watch::channel(false);
        let ffmpeg = discover("ffmpeg", &cancel).await.unwrap();
        let ffprobe = discover("ffprobe", &cancel).await.unwrap();
        let mut args: Vec<OsString> = [
            "-v",
            "error",
            "-nostdin",
            "-n",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=32x24:rate=120:duration=12",
            "-f",
            "lavfi",
            "-i",
            "sine=sample_rate=48000:duration=12",
            "-i",
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        args.push(subtitles.as_os_str().to_owned());
        args.extend(["-i".into(), late.as_os_str().to_owned()]);
        args.extend(
            [
                "-map", "0:v", "-map", "1:a", "-map", "2:s", "-map", "3:s", "-c:v", "ffv1", "-c:a",
                "flac", "-c:s", "ass",
            ]
            .into_iter()
            .map(OsString::from),
        );
        args.push(input.as_os_str().to_owned());
        let output = supervisor::run_capture(
            &CommandSpec {
                executable: ffmpeg,
                args,
                cwd: None,
            },
            cancel.clone(),
            64 * 1024,
            Duration::from_secs(30),
        )
        .await
        .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let document = probe(&ffprobe, &input, &cancel, Some(&[0, 1, 2]))
            .await
            .unwrap();
        assert_eq!(document.streams[2].packet_start_time, Some(0.740));
        assert_eq!(document.streams[2].nb_read_packets.as_deref(), Some("1"));
        assert!(document.streams[0].packet_start_time.is_none());
        let headers = probe_headers(&ffprobe, &input, &cancel, Some(&[0, 1, 2, 3]))
            .await
            .unwrap();
        let cues = container::probe_cues(&ffprobe, &input, headers, &[2, 3], &cancel)
            .await
            .unwrap();
        assert_eq!(cues.streams[2].packet_start_time, Some(0.740));
        assert_eq!(cues.streams[3].packet_start_time, Some(10.500));
        assert!(
            cues.streams
                .iter()
                .all(|stream| stream.nb_read_packets.is_none())
        );
        let without_subtitles = probe(&ffprobe, &input, &cancel, Some(&[0, 1]))
            .await
            .unwrap();
        assert!(
            without_subtitles.streams[2].packet_start_time.is_none(),
            "Unselected subtitle tracks must not require supplemental packet inspection"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn progress_rejects_missing_negative_and_nonfinite_values() {
        assert_eq!(progress_seconds("out_time_us=1234567"), Some(1.234567));
        for line in [
            "out_time_us=N/A",
            "out_time_us=NaN",
            "out_time_us=-1",
            "progress=end",
        ] {
            assert_eq!(progress_seconds(line), None);
        }
    }

    #[tokio::test]
    async fn immediate_cancel_and_shutdown_prevent_publication_and_new_jobs() {
        let dir = std::env::temp_dir();
        let manager = JobManager::new(dir.join("jesses-unstarted-logs"));
        let request = RemuxRequest {
            input_path: dir.join("missing-source.mkv").to_string_lossy().into(),
            output_path: dir.join("missing-output.mkv").to_string_lossy().into(),
            stream_indices: vec![0],
        };
        let job = manager.start_remux(request.clone()).await.unwrap();
        manager.cancel_job(job.id).await.unwrap();
        manager.shutdown().await;
        assert_eq!(manager.list_jobs().await[0].state, JobState::Canceled);
        assert_eq!(
            manager.start_remux(request).await.unwrap_err().code,
            "APP_CLOSING"
        );
    }

    #[tokio::test]
    async fn cancellation_before_finalization_cannot_publish() {
        let nonce = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "jesses-cancel-finalize-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir(&dir).unwrap();
        let input = dir.join("source.mkv");
        let output = dir.join("output.mkv");
        std::fs::write(&input, b"source").unwrap();
        let source = Source::open(&input).unwrap();
        let mut temporary = Temporary::create(&output, "cancel").unwrap();
        let manager = JobManager::new(dir.join("logs"));
        let (_sender, receiver) = watch::channel(true);
        assert_eq!(
            manager
                .finalize(
                    "id",
                    &receiver,
                    &source,
                    None,
                    &temporary,
                    &output,
                    None,
                    &mut Vec::new()
                )
                .await
                .unwrap_err()
                .code,
            "JOB_CANCELED"
        );
        assert!(!output.exists());
        let mp4 = dir.join("output.mp4");
        assert_eq!(
            manager
                .finalize(
                    "id",
                    &receiver,
                    &source,
                    None,
                    &temporary,
                    &mp4,
                    None,
                    &mut Vec::new()
                )
                .await
                .unwrap_err()
                .code,
            "JOB_CANCELED"
        );
        assert!(!mp4.exists());
        temporary.cleanup().unwrap();
        drop(source);
        assert_eq!(std::fs::read(input).unwrap(), b"source");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_cancel_after_stop_keeps_the_stop_and_its_progress() {
        let dir = std::env::temp_dir();
        let manager = JobManager::new(dir.join("jesses-stop-then-cancel-logs"));
        let _slot = manager.execution.lock().await;
        let job = manager
            .enqueue_encode(EncodeRequest {
                source: RemuxRequest {
                    input_path: dir.join("missing-stop-source.mkv").to_string_lossy().into(),
                    output_path: dir.join("missing-stop-output.mkv").to_string_lossy().into(),
                    stream_indices: vec![0],
                },
                settings: EncodeSettings {
                    encoder: media_core::VideoEncoder::SvtAv1,
                    crf: 30,
                    preset: 8,
                    ..Default::default()
                },
            })
            .await
            .unwrap();
        manager.stop_job(job.id.clone()).await.unwrap();
        // The UI releasing its wait sends cancel_job, and the footer's Stop
        // also stops the queue; neither may turn the stop into a discard.
        assert_eq!(
            manager.cancel_job(job.id.clone()).await.unwrap().state,
            JobState::Stopping
        );
        let after_queue_stop = manager.cancel_all_jobs().await.unwrap();
        assert_eq!(after_queue_stop[0].state, JobState::Stopping);
        tokio::time::timeout(Duration::from_secs(2), manager.shutdown())
            .await
            .unwrap();
        assert_eq!(manager.list_jobs().await[0].state, JobState::Stopped);
    }

    #[tokio::test]
    async fn stop_queue_cancels_waiters_without_starting_and_preserves_settings() {
        let dir = std::env::temp_dir();
        let manager = JobManager::new(dir.join("jesses-queue-test-logs"));
        let slot = manager.execution.lock().await;
        for index in 0..3 {
            manager
                .enqueue_encode(EncodeRequest {
                    source: RemuxRequest {
                        input_path: dir
                            .join("missing-queue-source.mkv")
                            .to_string_lossy()
                            .into(),
                        output_path: dir
                            .join(format!("missing-queue-output-{index}.mkv"))
                            .to_string_lossy()
                            .into(),
                        stream_indices: vec![0],
                    },
                    settings: EncodeSettings {
                        preset: index + 4,
                        encoder: if index == 1 {
                            media_core::VideoEncoder::X264
                        } else {
                            media_core::VideoEncoder::SvtAv1
                        },
                        crf: if index == 1 { 23 } else { 30 },
                        ..Default::default()
                    },
                })
                .await
                .unwrap();
        }
        assert!(
            manager
                .list_jobs()
                .await
                .iter()
                .all(|job| job.state == JobState::Queued)
        );
        manager.cancel_all_jobs().await.unwrap();
        // Workers waiting for the execution slot must respond to cancellation
        // even while the current operation still owns the slot.
        tokio::time::timeout(Duration::from_secs(2), manager.shutdown())
            .await
            .unwrap();
        let jobs = manager.list_jobs().await;
        assert!(jobs.iter().all(|job| job.state == JobState::Canceled));
        assert_eq!(
            jobs.iter()
                .map(|job| job.encode_settings.as_ref().unwrap().preset)
                .collect::<Vec<_>>(),
            vec![6, 5, 4]
        );
        assert!(
            jobs.iter()
                .all(|job| !job.logs.iter().any(|line| line.contains("Checking")))
        );
        assert_eq!(
            jobs[1].encode_settings.as_ref().unwrap().encoder,
            media_core::VideoEncoder::X264
        );
        assert_eq!(jobs[1].encode_settings.as_ref().unwrap().crf, 23);
        drop(slot);
    }

    #[tokio::test]
    async fn unfinished_history_reopens_as_interrupted_without_touching_files() {
        for settings in [
            EncodeSettings::default(),
            EncodeSettings {
                encoder: media_core::VideoEncoder::X264,
                crf: 23,
                preset: 5,
                ..Default::default()
            },
        ] {
            let path = std::env::temp_dir().join(format!(
                "jesses-recovery-{}-{}",
                std::process::id(),
                NEXT_ID.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            let input = path.join("source.mkv");
            let output = path.join("existing.mkv");
            std::fs::write(&input, b"original source").unwrap();
            std::fs::write(&output, b"existing output").unwrap();
            let (history, _) = history::History::open(path.join("history")).await.unwrap();
            history
                .save(vec![JobSnapshot {
                    id: "previous-session-job".into(),
                    state: JobState::Running,
                    request: RemuxRequest {
                        input_path: input.to_string_lossy().into(),
                        output_path: output.to_string_lossy().into(),
                        stream_indices: vec![0],
                    },
                    encode_settings: Some(settings.clone()),
                    edited_command: None,
                    mux_request: None,
                    recovery: None,
                    standalone_recovery: None,
                    input_size_bytes: None,
                    output_size_bytes: None,
                    encoder_progress: None,
                    progress_seconds: Some(1.0),
                    duration_seconds: Some(5.0),
                    log_start_sequence: 0,
                    logs: vec!["Started with saved settings".into()],
                    error: None,
                    log_path: None,
                }])
                .await
                .unwrap();
            drop(history);
            if settings.encoder == media_core::VideoEncoder::SvtAv1 {
                // Reopen an actual pre-encoder-field record, including the old
                // standalone backend spelling, through the history boundary.
                let record_path = path.join("history").join("jobs.json");
                let mut record: serde_json::Value =
                    serde_json::from_slice(&std::fs::read(&record_path).unwrap()).unwrap();
                let saved = record["jobs"][0]["encodeSettings"].as_object_mut().unwrap();
                saved.remove("encoder");
                saved.insert("backend".into(), serde_json::json!("svtAv1"));
                std::fs::write(record_path, serde_json::to_vec(&record).unwrap()).unwrap();
            }
            let manager = JobManager::open(path.join("logs"), path.join("history")).await;
            manager.ready().await.unwrap();
            let jobs = manager.list_jobs().await;
            assert_eq!(jobs[0].state, JobState::Interrupted);
            assert_eq!(jobs[0].error.as_ref().unwrap().code, "JOB_INTERRUPTED");
            assert_eq!(jobs[0].encode_settings, Some(settings));
            manager.shutdown().await;
            drop(manager);
            assert_eq!(std::fs::read(input).unwrap(), b"original source");
            assert_eq!(std::fs::read(output).unwrap(), b"existing output");
            assert!(!path.join("logs").exists());
            std::fs::remove_dir_all(path).unwrap();
        }
    }

    #[tokio::test]
    async fn unreadable_history_blocks_job_admission_without_erasing_it() {
        let path = std::env::temp_dir().join(format!(
            "jesses-invalid-history-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("jobs.json"), b"corrupt history retained").unwrap();
        let manager = JobManager::open(path.join("logs"), path.clone()).await;
        assert_eq!(
            manager.ready().await.unwrap_err().code,
            "JOB_HISTORY_FAILED"
        );
        let error = manager
            .start_remux(RemuxRequest {
                input_path: path.join("source.mkv").to_string_lossy().into(),
                output_path: path.join("output.mkv").to_string_lossy().into(),
                stream_indices: vec![0],
            })
            .await
            .unwrap_err();
        assert_eq!(error.code, "JOB_HISTORY_FAILED");
        assert_eq!(
            std::fs::read(path.join("jobs.json")).unwrap(),
            b"corrupt history retained"
        );
        drop(manager);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[tokio::test]
    async fn storage_failure_is_not_reported_as_user_cancellation() {
        let path = std::env::temp_dir().join(format!(
            "jesses-history-failure-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let manager = JobManager::open(path.join("logs"), path.join("history")).await;
        manager.ready().await.unwrap();
        let slot = manager.execution.lock().await;
        let job = manager
            .enqueue_encode(EncodeRequest {
                source: RemuxRequest {
                    input_path: path.join("source.mkv").to_string_lossy().into(),
                    output_path: path.join("output.mkv").to_string_lossy().into(),
                    stream_indices: vec![0],
                },
                settings: EncodeSettings::default(),
            })
            .await
            .unwrap();
        assert!(
            job.log_path
                .as_ref()
                .unwrap()
                .ends_with(&format!("{}.log", job.id))
        );
        let record = path.join("history/jobs.json");
        let saved = path.join("history/previous.json");
        std::fs::rename(&record, &saved).unwrap();
        std::fs::create_dir(&record).unwrap();
        manager
            .phase(&job.id, JobState::Preparing, "Preparing a job.")
            .await;
        tokio::time::timeout(Duration::from_secs(2), manager.shutdown())
            .await
            .unwrap();
        let jobs = manager.list_jobs().await;
        assert_eq!(jobs[0].state, JobState::Failed);
        assert_eq!(jobs[0].error.as_ref().unwrap().code, "JOB_HISTORY_FAILED");
        assert!(std::fs::read_to_string(saved).unwrap().contains(&job.id));
        assert!(!path.join("output.mkv").exists());
        drop(slot);
        drop(manager);
        std::fs::remove_dir_all(path).unwrap();
    }
}
