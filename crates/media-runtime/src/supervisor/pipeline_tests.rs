use super::*;
use std::{
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};
use tokio::io::ReadBuf;

pub(super) const RAW_MARKER: &[u8] = b"RAW_BYTES_MUST_NEVER_ENTER_TEXT_LOGS\0\xff\xfe\r\n";
pub(super) const BINARY_CHUNKS: usize = 256;
const PAUSE_CYCLES: usize = 3;

pub(super) fn binary_block() -> [u8; RECORD_BYTES] {
    std::array::from_fn(|index| (index % 256) as u8)
}

/// Position-dependent bytes, so lost, repeated or reordered blocks are visible.
fn sized_payload(bytes: usize) -> Vec<u8> {
    (0_u32..)
        .flat_map(|word| word.wrapping_mul(0x9e37_79b1).to_le_bytes())
        .take(bytes)
        .collect()
}

fn fixture_number(path: &Path, name: &str) -> usize {
    std::fs::read_to_string(path.join(name))
        .unwrap()
        .parse()
        .unwrap()
}

/// Writes the marker and then exactly `bytes` payload bytes.
pub(super) fn sized_producer(path: &Path) {
    use std::io::Write;
    let mut stdout = fixture_stdout_file();
    stdout.write_all(RAW_MARKER).unwrap();
    // A stopped consumer closes the pipe; the relay reports that, not this tool.
    let sent = stdout.write_all(&sized_payload(fixture_number(path, "bytes")));
    std::process::exit(if sent.is_ok() { 0 } else { 3 });
}

/// Consumes the payload in one of the ways a real encoder can.
pub(super) fn sized_consumer(path: &Path, mode: &str) {
    use std::io::Read;
    let mut stdin = fixture_stdin_file();
    let mut seen = Vec::new();
    while !seen.ends_with(RAW_MARKER) {
        let mut byte = [0];
        stdin.read_exact(&mut byte).unwrap();
        seen.push(byte[0]);
    }
    match mode {
        "partial-consumer" => {
            let wanted = fixture_number(path, "bytes") - fixture_number(path, "unread");
            stdin.read_exact(&mut vec![0; wanted]).unwrap();
            std::process::exit(0);
        }
        "slow-consumer" => {
            let mut received = Vec::new();
            let mut block = vec![0; 48 * 1024];
            let gated = path.join("pause-gate").is_file();
            for index in 0.. {
                let count = stdin.read(&mut block).unwrap();
                if count == 0 {
                    break;
                }
                received.extend_from_slice(&block[..count]);
                if gated && index < PAUSE_CYCLES {
                    std::fs::write(path.join(format!("ready-{index}")), b"").unwrap();
                    let release = path.join(format!("read-{index}"));
                    while !release.exists() {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    std::fs::write(path.join(format!("resumed-{index}")), b"").unwrap();
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            std::fs::write(path.join("received.bin"), received).unwrap();
            std::process::exit(0);
        }
        // After this helper returns, fake_tool stays alive in its sleep loop.
        "closed-stdin-consumer" => drop(stdin),
        _ => unreachable!(),
    }
}

fn sized_fixtures(consumer: &str, bytes: usize, unread: usize) -> (Fixture, Fixture) {
    let (producer, consumer) = fixtures("sized-producer", consumer);
    for fixture in [&producer, &consumer] {
        std::fs::write(fixture.0.join("bytes"), bytes.to_string()).unwrap();
        std::fs::write(fixture.0.join("unread"), unread.to_string()).unwrap();
    }
    (producer, consumer)
}

/// Every caller must finish well inside the pipeline's own 30 second limit.
async fn run_sized(
    producer: &Fixture,
    consumer: &Fixture,
) -> Result<PipelineResult, SupervisorError> {
    let (_cancel, receiver) = watch::channel(false);
    let (events, _unread) = mpsc::channel(1);
    tokio::time::timeout(
        Duration::from_secs(15),
        run_pipeline(
            &producer.spec(),
            &consumer.spec(),
            receiver,
            events,
            &producer.0.join("pipeline.log"),
            Duration::from_secs(30),
        ),
    )
    .await
    .expect("the pipeline must not wait for a stopped consumer")
}

fn is_early_exit(result: &Result<PipelineResult, SupervisorError>) -> bool {
    match result {
        Err(SupervisorError::EarlyConsumerExit) => true,
        Err(SupervisorError::Io(error)) => error.kind() == io::ErrorKind::BrokenPipe,
        _ => false,
    }
}

#[cfg(windows)]
#[tokio::test]
async fn consumer_success_with_more_than_a_windows_pipe_unread_is_rejected() {
    // The default Windows consumer pipe can absorb 4 KiB. Unix capacities
    // depend on the kernel and page size, not on our relay buffer.
    for unread in [4097, 8192, 500_000] {
        for bytes in [unread, 1_500_000] {
            let (producer, consumer) = sized_fixtures("partial-consumer", bytes, unread);
            let result = run_sized(&producer, &consumer).await;
            assert!(
                is_early_exit(&result),
                "{unread} of {bytes} bytes unread: {result:?}"
            );
            assert_dead(&[producer.pid(0).await, consumer.pid(0).await]).await;
        }
    }
}

#[tokio::test]
async fn consumer_exit_with_a_small_remainder_finishes_without_hanging() {
    // This much fits in the default pipe, so whether the relay notices depends
    // on which exit it sees first. It must still end promptly and cleanly.
    for unread in [0, 1, 4096] {
        let (producer, consumer) = sized_fixtures("partial-consumer", 1_500_000, unread);
        let result = run_sized(&producer, &consumer).await;
        assert!(
            result.is_ok() || is_early_exit(&result),
            "{unread} bytes unread: {result:?}"
        );
        assert_dead(&[producer.pid(0).await, consumer.pid(0).await]).await;
    }
}

#[tokio::test]
async fn consumer_that_closes_stdin_but_keeps_running_is_stopped() {
    let (producer, consumer) = sized_fixtures("closed-stdin-consumer", 3_000_000, 0);
    let result = run_sized(&producer, &consumer).await;
    assert!(
        matches!(&result, Err(SupervisorError::Io(error)) if error.kind() == io::ErrorKind::BrokenPipe),
        "{result:?}"
    );
    assert_dead(&[producer.pid(0).await, consumer.pid(0).await]).await;
}

#[tokio::test]
async fn slow_consumer_receives_small_and_large_streams_exactly() {
    for bytes in [
        0,
        1,
        4096,
        4097,
        RELAY_BYTES - 1,
        RELAY_BYTES,
        RELAY_BYTES + 1,
        3_000_001,
    ] {
        let (producer, consumer) = sized_fixtures("slow-consumer", bytes, 0);
        let result = run_sized(&producer, &consumer).await.unwrap();
        assert!(result.producer_status.success() && result.consumer_status.success());
        // The native test harness writes its own header before the marker.
        assert!(result.bytes_transferred >= (RAW_MARKER.len() + bytes) as u64);
        let received = std::fs::read(consumer.0.join("received.bin")).unwrap();
        assert!(received == sized_payload(bytes), "{bytes} byte stream");
    }
}

#[tokio::test]
async fn paused_pipeline_resumes_from_backpressure_without_losing_bytes() {
    let bytes = 6_000_000;
    let (producer, consumer) = sized_fixtures("slow-consumer", bytes, 0);
    std::fs::write(consumer.0.join("pause-gate"), b"").unwrap();
    let control = PauseControl::default();
    let pipeline = with_pause(control.clone(), run_sized(&producer, &consumer));
    let pause = async {
        // Stop the reader after a real payload read. It cannot race ahead
        // and finish the stream while the parent is waiting to be scheduled.
        for index in 0..PAUSE_CYCLES {
            let ready = consumer.0.join(format!("ready-{index}"));
            tokio::time::timeout(Duration::from_secs(5), async {
                while !ready.exists() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("consumer should reach the next read gate");
            control.set_paused(true).unwrap();
            std::fs::write(consumer.0.join(format!("read-{index}")), b"").unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert!(!consumer.0.join(format!("resumed-{index}")).exists());
            control.set_paused(false).unwrap();
        }
    };
    let (result, ()) = tokio::join!(pipeline, pause);
    assert!(result.unwrap().consumer_status.success());
    let received = std::fs::read(consumer.0.join("received.bin")).unwrap();
    assert!(received == sized_payload(bytes));
}

fn fixtures(producer: &str, consumer: &str) -> (Fixture, Fixture) {
    let producer = Fixture::new(producer);
    let consumer = Fixture::new(consumer);
    std::fs::write(producer.0.join("peer"), consumer.0.to_str().unwrap()).unwrap();
    std::fs::write(consumer.0.join("peer"), producer.0.to_str().unwrap()).unwrap();
    (producer, consumer)
}

#[tokio::test]
async fn binary_pipeline_preserves_all_bytes_and_keeps_them_out_of_logs() {
    let (producer, consumer) = fixtures("binary-producer", "binary-consumer");
    let (_cancel, receiver) = watch::channel(false);
    let (events, _unread) = mpsc::channel(1);
    let log = producer.0.join("pipeline.log");
    let result = run_pipeline(
        &producer.spec(),
        &consumer.spec(),
        receiver,
        events,
        &log,
        Duration::from_secs(15),
    )
    .await
    .unwrap();
    assert!(result.producer_status.success());
    assert!(result.consumer_status.success());
    let output = std::fs::read(consumer.0.join("received.bin")).unwrap();
    assert_eq!(result.bytes_transferred, output.len() as u64);
    // The native test harness emits a small header; everything after the marker
    // is binary fixture data, including every possible byte and CR/LF/NUL.
    let marker = output
        .windows(RAW_MARKER.len())
        .position(|value| value == RAW_MARKER)
        .unwrap();
    let binary = &output[marker + RAW_MARKER.len()..];
    assert_eq!(binary.len(), BINARY_CHUNKS * RECORD_BYTES);
    assert!(
        binary
            .as_chunks::<RECORD_BYTES>()
            .0
            .iter()
            .all(|block| *block == binary_block())
    );
    let log = std::fs::read(log).unwrap();
    assert!(
        !log.windows(RAW_MARKER.len())
            .any(|value| value == RAW_MARKER)
    );
    let text = std::str::from_utf8(&log).unwrap();
    assert!(text.contains("[producer] producer diagnostic"));
    assert!(text.contains("[consumer] consumer diagnostic"));
    assert!(text.contains("[consumer] consumer complete"));
    assert_dead(&[producer.pid(0).await, consumer.pid(0).await]).await;
}

#[tokio::test]
async fn pipeline_file_sink_is_binary_exact_without_stdout_events() {
    let (producer, consumer) = fixtures("binary-producer", "binary-relay");
    let output_path = consumer.0.join("encoded.bin");
    let output = std::fs::File::create(&output_path).unwrap();
    let (_cancel, receiver) = watch::channel(false);
    let (events, mut receiver_events) = mpsc::channel(512);
    let log = producer.0.join("pipeline.log");
    let result = run_pipeline_to_file(
        &producer.spec(),
        &consumer.spec(),
        receiver,
        events,
        &log,
        Duration::from_secs(15),
        output,
    )
    .await
    .unwrap();
    assert!(result.producer_status.success() && result.consumer_status.success());
    let output = std::fs::read(output_path).unwrap();
    let marker = output
        .windows(RAW_MARKER.len())
        .position(|value| value == RAW_MARKER)
        .unwrap();
    let binary = &output[marker + RAW_MARKER.len()..];
    assert_eq!(binary.len(), BINARY_CHUNKS * RECORD_BYTES);
    assert!(
        binary
            .as_chunks::<RECORD_BYTES>()
            .0
            .iter()
            .all(|block| *block == binary_block())
    );
    while let Ok(event) = receiver_events.try_recv() {
        assert!(
            matches!(event, ProcessEvent::Stderr(_)),
            "raw stdout leaked to diagnostics"
        );
    }
    let log = std::fs::read_to_string(log).unwrap();
    assert!(!log.contains("RAW_BYTES_MUST_NEVER_ENTER_TEXT_LOGS"));
    assert!(log.contains("binary relay diagnostic"));
}

#[tokio::test]
async fn file_sink_stdout_is_seekable_for_encoder_header_rewrites() {
    let (producer, consumer) = fixtures("binary-producer", "seekable-consumer");
    let output_path = consumer.0.join("seekable.bin");
    let output = std::fs::File::create(&output_path).unwrap();
    let (_cancel, receiver) = watch::channel(false);
    let (events, mut receiver_events) = mpsc::channel(512);
    let result = run_pipeline_to_file(
        &producer.spec(),
        &consumer.spec(),
        receiver,
        events,
        &producer.0.join("pipeline.log"),
        Duration::from_secs(15),
        output,
    )
    .await
    .unwrap();
    let output = std::fs::read(output_path).unwrap();
    assert!(result.producer_status.success() && result.consumer_status.success());
    assert_eq!(&output[..8], b"HEADdone");
    assert_eq!(output.len() as u64, result.bytes_transferred + 8);
    assert_eq!(&output[output.len() - RECORD_BYTES..], &binary_block());
    while let Ok(event) = receiver_events.try_recv() {
        assert!(matches!(event, ProcessEvent::Stderr(_)));
    }
}

#[tokio::test]
async fn file_sink_write_failure_stops_pipeline_and_cancel_releases_owned_file() {
    let (producer, consumer) = fixtures("binary-producer-tree", "binary-relay");
    let output_path = consumer.0.join("readonly.bin");
    std::fs::write(&output_path, b"preserve").unwrap();
    let output = std::fs::File::open(&output_path).unwrap();
    let (_cancel, receiver) = watch::channel(false);
    let (events, _unread) = mpsc::channel(1);
    let result = tokio::time::timeout(
        // Include startup and the native five-second tree teardown budget.
        Duration::from_secs(10),
        run_pipeline_to_file(
            &producer.spec(),
            &consumer.spec(),
            receiver,
            events,
            &producer.0.join("pipeline.log"),
            Duration::from_secs(30),
            output,
        ),
    )
    .await
    .unwrap_or_else(|error| {
        let log = std::fs::read(producer.0.join("pipeline.log")).unwrap_or_default();
        let tail = &log[log.len().saturating_sub(RECORD_BYTES)..];
        panic!(
            "invalid sink exceeded startup/cleanup bound: {error}; producer pid={:?}; consumer pid={:?}; diagnostic tail={}",
            std::fs::read_to_string(producer.0.join("pid")),
            std::fs::read_to_string(consumer.0.join("pid")),
            String::from_utf8_lossy(tail)
        );
    });
    assert!(
        matches!(
            result,
            Err(SupervisorError::Io(_)
                | SupervisorError::StageFailed { .. }
                | SupervisorError::EarlyConsumerExit)
        ),
        "the invalid sink must fail IO or its writer, not timeout or cleanup: {result:?}"
    );
    assert_eq!(std::fs::read(&output_path).unwrap(), b"preserve");
    // A sink error can occur before the tool helper itself starts. Every known
    // PID must be terminated; native job ownership also covers unobserved ones.
    for fixture in [&producer, &consumer] {
        if let Ok(pid) = std::fs::read_to_string(fixture.0.join("pid")) {
            assert_dead(&[pid.parse().unwrap()]).await;
        }
    }

    let (producer, consumer) = fixtures("binary-producer-tree", "blocked-consumer-tree");
    let output_path = consumer.0.join("cancelled.bin");
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1 | 2); // A surviving writer would prevent removal.
    }
    let output = options.open(&output_path).unwrap();
    let (cancel, receiver) = watch::channel(false);
    let (events, _unread) = mpsc::channel(1);
    let producer_spec = producer.spec();
    let consumer_spec = consumer.spec();
    let log = producer.0.join("pipeline.log");
    let task = tokio::spawn(async move {
        run_pipeline_to_file(
            &producer_spec,
            &consumer_spec,
            receiver,
            events,
            &log,
            Duration::from_secs(30),
            output,
        )
        .await
    });
    let pids = [
        producer.pid(0).await,
        producer.pid(1).await,
        producer.pid(2).await,
        consumer.pid(0).await,
        consumer.pid(1).await,
        consumer.pid(2).await,
    ];
    cancel.send(true).unwrap();
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .unwrap()
            .unwrap(),
        Err(SupervisorError::Cancelled)
    ));
    assert_dead(&pids).await;
    std::fs::remove_file(output_path)
        .expect("sink handle must be closed before cancellation returns");
}

#[tokio::test]
async fn cancel_file_pipeline_while_diagnostic_log_write_is_pending() {
    let (producer, consumer) = fixtures("binary-producer", "blocked-consumer-tree");
    let output_path = consumer.0.join("canceled.bin");
    let output = std::fs::File::create(&output_path).unwrap();
    let (cancel, receiver) = watch::channel(false);
    let (events, _unread) = mpsc::channel(1);
    let producer_spec = producer.spec();
    let consumer_spec = consumer.spec();
    let log = producer.0.join("pipeline.log");
    let write_started = Arc::new(tokio::sync::Notify::new());
    let pipeline = BLOCK_PIPELINE_LOG_WRITE.scope(
        Arc::clone(&write_started),
        run_pipeline_to_file(
            &producer_spec,
            &consumer_spec,
            receiver,
            events,
            &log,
            Duration::from_secs(30),
            output,
        ),
    );
    let cancel_after_write_begins = async {
        write_started.notified().await;
        let pids = [
            producer.pid(0).await,
            consumer.pid(0).await,
            consumer.pid(1).await,
            consumer.pid(2).await,
        ];
        cancel.send(true).unwrap();
        pids
    };
    let (result, pids) = tokio::time::timeout(Duration::from_secs(12), async {
        tokio::join!(pipeline, cancel_after_write_begins)
    })
    .await
    .expect("cancellation must release the suspended log write before flushing");
    assert!(matches!(result, Err(SupervisorError::Cancelled)));
    assert_dead(&pids).await;
    std::fs::remove_file(output_path).expect("canceled pipeline released its sink handle");
}

#[tokio::test]
async fn cancel_pipe_pipeline_with_stdout_queued_during_log_rotation() {
    let (producer, consumer) = fixtures("gated-producer", "rotation-stdout");
    let log = producer.0.join("pipeline.log");
    std::fs::File::create(&log)
        .unwrap()
        .set_len(LOG_BYTES - 4096)
        .unwrap();
    let (cancel, receiver) = watch::channel(false);
    let (events, mut notifications) = mpsc::channel(64);
    let producer_spec = producer.spec();
    let consumer_spec = consumer.spec();
    let rotation_started = Arc::new(tokio::sync::Notify::new());
    let pipeline = BLOCK_PIPELINE_LOG_ROTATION.scope(
        Arc::clone(&rotation_started),
        run_pipeline(
            &producer_spec,
            &consumer_spec,
            receiver,
            events,
            &log,
            Duration::from_secs(30),
        ),
    );
    let cancel_after_stdout_queues = async {
        // Rotation holds the log lock until cancellation. If it started before
        // the consumer's harness header was logged, the stdout drain would wait
        // for that lock and never read the line this test queues.
        loop {
            let event = notifications.recv().await.expect("consumer header event");
            if matches!(event, ProcessEvent::Stdout(line) if line == "running 1 test") {
                break;
            }
        }
        std::fs::write(producer.0.join("start"), b"").unwrap();
        rotation_started.notified().await;
        std::fs::write(consumer.0.join("emit-stdout"), b"").unwrap();
        loop {
            let event = notifications.recv().await.expect("consumer stdout event");
            if matches!(event, ProcessEvent::Stdout(line) if line == "queued stdout during rotation")
            {
                break;
            }
        }
        let pids = [producer.pid(0).await, consumer.pid(0).await];
        cancel.send(true).unwrap();
        pids
    };
    let (result, pids) = tokio::time::timeout(Duration::from_secs(12), async {
        tokio::join!(pipeline, cancel_after_stdout_queues)
    })
    .await
    .expect("cancellation must finish while a log rotation is suspended");
    assert!(matches!(result, Err(SupervisorError::Cancelled)));
    assert_dead(&pids).await;
}

#[tokio::test]
async fn upstream_failure_cannot_be_masked_by_consumer_or_hang_at_eof() {
    let (producer, consumer) = fixtures("binary-fail", "read-then-hang");
    let (_cancel, receiver) = watch::channel(false);
    let (events, _unread) = mpsc::channel(1);
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        run_pipeline(
            &producer.spec(),
            &consumer.spec(),
            receiver,
            events,
            &producer.0.join("pipeline.log"),
            Duration::from_secs(30),
        ),
    )
    .await
    .unwrap();
    assert!(
        matches!(result, Err(SupervisorError::StageFailed { stage: PipelineStage::Producer, status }) if status.code() == Some(7))
    );
    assert_dead(&[producer.pid(0).await, consumer.pid(0).await]).await;
}

#[tokio::test]
async fn consumer_early_success_and_failure_stop_the_producer() {
    for mode in ["early-consumer", "failed-consumer"] {
        let (producer, consumer) = fixtures("sleep", mode);
        let (_cancel, receiver) = watch::channel(false);
        let (events, _unread) = mpsc::channel(1);
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            run_pipeline(
                &producer.spec(),
                &consumer.spec(),
                receiver,
                events,
                &producer.0.join("pipeline.log"),
                Duration::from_secs(30),
            ),
        )
        .await
        .unwrap();
        // The harness writes a header even in sleep mode. A closed consumer
        // pipe may be observed before its process exit is ready, especially
        // with Unix's polled wait. Both outcomes must fail and stop both trees.
        let broken_pipe = matches!(
            &result,
            Err(SupervisorError::Io(error)) if error.kind() == std::io::ErrorKind::BrokenPipe
        );
        if mode == "early-consumer" {
            assert!(
                broken_pipe || matches!(result, Err(SupervisorError::EarlyConsumerExit)),
                "{result:?}"
            );
        } else {
            assert!(
                broken_pipe
                    || matches!(result, Err(SupervisorError::StageFailed { stage: PipelineStage::Consumer, status }) if status.code() == Some(9)),
                "{result:?}"
            );
        }
        assert_dead(&[producer.pid(0).await, consumer.pid(0).await]).await;
    }
}

#[tokio::test]
async fn cancel_or_drop_blocked_pipeline_stops_both_grandchild_trees() {
    for abort in [false, true] {
        let (producer, consumer) = fixtures("binary-producer-tree", "blocked-consumer-tree");
        let producer_spec = producer.spec();
        let consumer_spec = consumer.spec();
        let log = producer.0.join("pipeline.log");
        let (cancel, receiver) = watch::channel(false);
        let (events, _unread) = mpsc::channel(1);
        let task = tokio::spawn(async move {
            run_pipeline(
                &producer_spec,
                &consumer_spec,
                receiver,
                events,
                &log,
                Duration::from_secs(30),
            )
            .await
        });
        let pids = [
            producer.pid(0).await,
            producer.pid(1).await,
            producer.pid(2).await,
            consumer.pid(0).await,
            consumer.pid(1).await,
            consumer.pid(2).await,
        ];
        if abort {
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
        } else {
            cancel.send(true).unwrap();
            assert!(matches!(
                tokio::time::timeout(Duration::from_secs(5), task)
                    .await
                    .unwrap()
                    .unwrap(),
                Err(SupervisorError::Cancelled)
            ));
        }
        assert_dead(&pids).await;
    }
}

#[tokio::test]
async fn blocked_pipeline_timeout_stops_both_stages() {
    let (producer, consumer) = fixtures("binary-producer-tree", "blocked-consumer-tree");
    let (_cancel, receiver) = watch::channel(false);
    let (events, _unread) = mpsc::channel(1);
    let result = run_pipeline(
        &producer.spec(),
        &consumer.spec(),
        receiver,
        events,
        &producer.0.join("pipeline.log"),
        Duration::from_secs(2),
    )
    .await;
    assert!(matches!(result, Err(SupervisorError::Timeout)));
    assert_dead(&[
        producer.pid(0).await,
        producer.pid(1).await,
        producer.pid(2).await,
        consumer.pid(0).await,
        consumer.pid(1).await,
        consumer.pid(2).await,
    ])
    .await;
}

struct CountedReader(Arc<AtomicU64>);
impl AsyncRead for CountedReader {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let count = buffer.remaining();
        buffer.initialize_unfilled().fill(0xff);
        buffer.advance(count);
        self.0.fetch_add(count as u64, Ordering::SeqCst);
        Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn blocked_consumer_applies_backpressure_after_one_fixed_buffer() {
    let count = Arc::new(AtomicU64::new(0));
    let reader = CountedReader(count.clone());
    let (writer, _unread) = tokio::io::duplex(1024);
    let task =
        tokio::spawn(async move { transfer_binary(reader, writer, &AtomicBool::new(false)).await });
    tokio::time::timeout(Duration::from_secs(2), async {
        while count.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(25)).await;
    assert_eq!(count.load(Ordering::SeqCst), RELAY_BYTES as u64);
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
}

#[test]
fn public_supervisor_futures_remain_send_on_every_target() {
    fn assert_send<T: Send>(_: T) {}
    let spec = CommandSpec {
        executable: "unused".into(),
        args: vec![],
        cwd: None,
    };
    let (_cancel, receiver) = watch::channel(false);
    let (events, _unread) = mpsc::channel(1);
    assert_send(run_capture(
        &spec,
        receiver.clone(),
        1024,
        Duration::from_secs(1),
    ));
    assert_send(run_pipeline(
        &spec,
        &spec,
        receiver,
        events,
        Path::new("unused.log"),
        Duration::from_secs(1),
    ));
}

#[tokio::test]
async fn scoped_pause_halts_both_pipeline_trees_and_cancel_reaps_them() {
    let (producer, consumer) = fixtures("pause-tree", "pause-tree");
    let control = PauseControl::default();
    let active = control.clone();
    let (owner, receiver) = watch::channel(false);
    let (events, _unread) = mpsc::channel(64);
    let producer_spec = producer.spec();
    let consumer_spec = consumer.spec();
    let log = producer.0.join("scoped-pause.log");
    let mut task = tokio::spawn(async move {
        with_pause(
            active,
            run_pipeline(
                &producer_spec,
                &consumer_spec,
                receiver,
                events,
                &log,
                Duration::from_secs(15),
            ),
        )
        .await
    });
    let mut pids = Vec::new();
    let mut paths = Vec::new();
    for fixture in [&producer, &consumer] {
        for index in 0..3 {
            pids.push(fixture.pid(index).await);
            let mut path = fixture.0.clone();
            for _ in 0..index {
                path.push("child");
            }
            paths.push(path.join("ticks"));
        }
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    control.set_paused(true).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let lengths = paths
        .iter()
        .map(|path| std::fs::metadata(path).unwrap().len())
        .collect::<Vec<_>>();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        lengths,
        paths
            .iter()
            .map(|path| std::fs::metadata(path).unwrap().len())
            .collect::<Vec<_>>()
    );
    if let Err(error) = control.set_paused(false) {
        let result = tokio::time::timeout(Duration::from_secs(1), &mut task).await;
        panic!("could not resume paused pipeline: {error}; operation result: {result:?}");
    }
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(
        paths
            .iter()
            .zip(lengths)
            .all(|(path, previous)| std::fs::metadata(path).unwrap().len() > previous)
    );
    control.set_paused(true).unwrap();
    owner.send_replace(true);
    let result = tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(result, Err(SupervisorError::Cancelled)));
    assert_dead(&pids).await;
    assert!(control.set_paused(false).is_err());
}
