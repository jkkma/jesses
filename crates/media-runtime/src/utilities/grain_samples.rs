//! Seek to independently measured clips and extend their models over the source timeline.
use super::*;

const TABLE_TICKS: u64 = 10_000_000;
const PROVIDER_LAST_TICK: u64 = i64::MAX as u64;
const MAX_PACKETS: usize = 2_000_000;

pub(super) struct Sampling {
    pub(super) count: u16,
    pub(super) strength: u8,
    pub(super) keep_reference: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ratio {
    num: u64,
    den: u64,
}

impl Ratio {
    fn parse(text: Option<&str>) -> Option<Self> {
        let (num, den) = text?.split_once('/')?;
        let num: u32 = num.parse().ok()?;
        let den: u32 = den.parse().ok()?;
        (num > 0 && den > 0).then_some(Self {
            num: num.into(),
            den: den.into(),
        })
    }
}

#[derive(Clone, Copy)]
struct Packet {
    pts: u64,
    duration: u64,
    key: bool,
}

struct Timeline {
    rate: Ratio,
    time_base: Ratio,
    packets: Vec<Packet>,
}

struct SampleInput<'a> {
    path: &'a Path,
    stream: &'a ProbeStream,
    timeline: Timeline,
}

impl Timeline {
    fn validate(&mut self) -> Result<(), &'static str> {
        self.packets.sort_unstable_by_key(|packet| packet.pts);
        let frame_scale = u128::from(self.rate.den) * u128::from(self.time_base.den);
        let tick_scale = u128::from(self.rate.num) * u128::from(self.time_base.num);
        // MKV can quantize otherwise constant frame times to milliseconds.
        // Keep the tolerance below one tenth of a frame and at most 1 ms.
        if tick_scale * 10 > frame_scale || self.time_base.num * 1000 > self.time_base.den {
            return Err("The source timestamp clock is too coarse for sampling.");
        }
        if !self.packets.first().is_some_and(|p| p.key && p.pts == 0) {
            return Err(
                "Sampling requires the first video packet to be a keyframe at timestamp zero.",
            );
        }
        for (frame, packet) in self.packets.iter().enumerate() {
            let expected = frame as u128 * frame_scale;
            let position = u128::from(packet.pts) * tick_scale;
            let duration = u128::from(packet.duration) * tick_scale;
            if position.abs_diff(expected) > tick_scale
                || duration.abs_diff(frame_scale) > tick_scale
            {
                return Err("The packet timestamps do not match a constant frame rate.");
            }
        }
        Ok(())
    }

    fn sample_plan(&self, count: usize) -> Result<Vec<Sample>, &'static str> {
        let frame_count = self.packets.len();
        let sample_length = self.rate.num.div_ceil(self.rate.den) as usize;
        if frame_count < 2 * count * sample_length {
            return Err(
                "Choose fewer clips or Full video. Each section must contain at least two seconds of video.",
            );
        }
        let mut plan = Vec::with_capacity(count);
        let mut keyframe = 0;
        let mut next_packet = 1;
        // FFmpeg can seek about 130 ms earlier for streams with decoder delay.
        // Budget the preceding keyframe for that earlier position as well.
        let seek_margin = (150 * self.time_base.den).div_ceil(1000 * self.time_base.num);
        for index in 0..count {
            let region_start = index * frame_count / count;
            let region_end = (index + 1) * frame_count / count;
            let start = region_start + (region_end - region_start - sample_length) / 2;
            let earliest_seek = self.packets[start].pts.saturating_sub(seek_margin);
            while next_packet <= start && self.packets[next_packet].pts <= earliest_seek {
                if self.packets[next_packet].key {
                    keyframe = next_packet;
                }
                next_packet += 1;
            }
            if start - keyframe > 15 * sample_length {
                return Err(
                    "A sample would need more than 15 seconds of keyframe preroll. Choose fewer clips or Full video.",
                );
            }
            plan.push(Sample {
                start,
                end: start + sample_length,
                preroll: start - keyframe,
                region_start,
                region_end,
            });
        }
        let expected_decode: usize = plan.iter().map(|s| s.end - s.start + s.preroll).sum();
        if expected_decode > frame_count * 3 / 4 {
            return Err(
                "Seeking from the preceding keyframes would decode most of the source. Choose fewer clips or Full video.",
            );
        }
        Ok(plan)
    }

    fn boundary(&self, frame: usize) -> u64 {
        match frame {
            0 => 0,
            x if x == self.packets.len() => {
                let last = self.packets[x - 1];
                let packet_end = u128::from(last.pts + last.duration)
                    * u128::from(self.time_base.num)
                    * u128::from(TABLE_TICKS);
                let actual = packet_end.div_ceil(u128::from(self.time_base.den));
                let nominal = (x as u128 * u128::from(self.rate.den) * u128::from(TABLE_TICKS))
                    .div_ceil(u128::from(self.rate.num));
                actual.max(nominal) as u64
            }
            x => {
                // Use the gap between displayed frames so the boundary selects the
                // same frame on the source clock and on an exact encoder clock.
                let pair = self.packets[x - 1].pts + self.packets[x].pts;
                (u128::from(pair) * u128::from(self.time_base.num) * u128::from(TABLE_TICKS)
                    / (2 * u128::from(self.time_base.den))) as u64
            }
        }
    }

    fn provider_tick(&self, frame: usize) -> u64 {
        frame as u64 * TABLE_TICKS * self.rate.den / self.rate.num
    }
}

#[derive(Debug)]
struct Sample {
    start: usize,
    end: usize,
    preroll: usize,
    region_start: usize,
    region_end: usize,
}

fn unsupported(path: &Path, reason: impl std::fmt::Display) -> AppError {
    error(
        "UTILITY_GRAIN_SAMPLING_UNSUPPORTED",
        format!("{reason} Sampled measurement requires seekable constant-frame-rate video."),
        Some(path),
    )
}

fn first_video(document: &ProbeDocument) -> Option<&ProbeStream> {
    document
        .streams
        .iter()
        .find(|stream| stream.codec_type.as_deref() == Some("video"))
}

async fn packet_timeline(
    ffprobe: &Path,
    source: &Path,
    video: &ProbeStream,
    cancel: &watch::Receiver<bool>,
) -> Result<Timeline, AppError> {
    let rate = Ratio::parse(video.avg_frame_rate.as_deref())
        .filter(|r| r.num >= 10 * r.den && r.num <= 120 * r.den)
        .ok_or_else(|| unsupported(source, "Sampling supports frame rates from 10 to 120 fps."))?;
    let time_base = Ratio::parse(video.time_base.as_deref())
        .ok_or_else(|| unsupported(source, "The video has no usable timestamp clock."))?;
    progress::phase("inspect", "Checking the video packet clock for sampling");
    let output = run_streaming_stdout(
        &CommandSpec {
            executable: ffprobe.to_owned(),
            args: vec![
                "-v".into(),
                "error".into(),
                "-select_streams".into(),
                video.index.to_string().into(),
                "-show_packets".into(),
                "-show_entries".into(),
                "packet=pts,duration,flags".into(),
                "-of".into(),
                "compact=p=0:nk=0".into(),
                os(source),
            ],
            cwd: None,
        },
        cancel.clone(),
        65536,
        MEDIA_LIMIT,
        move |reader| {
            let mut timeline = Timeline {
                rate,
                time_base,
                packets: read_packets(reader)?,
            };
            timeline.validate()?;
            Ok(timeline)
        },
    )
    .await
    .map_err(|cause| match cause {
        SupervisorError::OutputParse(detail) => unsupported(source, detail),
        other => process_error(other, Some(source)),
    })?;
    if !output.status.success() || !output.stderr.is_empty() {
        return Err(unsupported(
            source,
            format!(
                "FFprobe could not inspect the packet clock. {}",
                diagnostic_tail(&output.stderr)
            ),
        ));
    }
    Ok(output.value)
}

fn read_packets(reader: &mut dyn Read) -> Result<Vec<Packet>, String> {
    let mut reader = BufReader::new(reader);
    let mut line = String::new();
    let mut packets = Vec::new();
    loop {
        line.clear();
        let size = (&mut reader)
            .take(1025)
            .read_line(&mut line)
            .map_err(|cause| cause.to_string())?;
        if size == 0 {
            return Ok(packets);
        }
        if size > 1024 || packets.len() == MAX_PACKETS {
            return Err("The video packet timeline exceeds the sampling limit.".into());
        }
        let mut fields = line
            .trim_end()
            .split('|')
            .filter_map(|field| field.split_once('='));
        let (mut pts, mut duration, mut flags) = (None, None, None);
        for (key, value) in &mut fields {
            match key {
                "pts" => pts = value.parse::<u64>().ok(),
                "duration" => duration = value.parse::<u64>().ok(),
                "flags" => flags = Some(value),
                _ => (),
            }
        }
        let (Some(pts), Some(duration), Some(flags)) = (pts, duration, flags) else {
            return Err("A video packet lacks a nonnegative timestamp, duration or flags.".into());
        };
        if pts >= (1 << 50) || duration == 0 || duration >= (1 << 32) || flags.contains(['C', 'D'])
        {
            return Err(
                "A video packet has unsupported timing, corruption or a discard flag.".into(),
            );
        }
        packets.push(Packet {
            pts,
            duration,
            key: flags.contains('K'),
        });
    }
}

async fn write_clip(
    ffmpeg: &Path,
    input: &SampleInput<'_>,
    sample: &Sample,
    filter: &str,
    scratch: &Scratch,
    cancel: &watch::Receiver<bool>,
    action: &str,
) -> Result<(PathBuf, PathBuf, usize), AppError> {
    let SampleInput {
        path: source,
        stream: video,
        timeline,
    } = input;
    let pts_start = timeline.packets[sample.start].pts;
    let pts_end = timeline.packets[sample.end].pts;
    let micros = u128::from(pts_start) * u128::from(timeline.time_base.num) * 1_000_000
        / u128::from(timeline.time_base.den);
    let seek = format!("{}.{:06}", micros / 1_000_000, micros % 1_000_000);
    let pixel = video.pix_fmt.as_deref().unwrap_or_default();
    let frame_limit = sample.preroll + sample.end - sample.start + 12;
    let clock = format!("{}/{}", timeline.rate.den, timeline.rate.num);
    let graph = format!(
        "[0:v:0]trim=end_frame={frame_limit},showinfo=checksum=0,trim=start_pts={pts_start}:end_pts={pts_end},settb={clock},setpts=N,split[src][ref];[ref]{filter}[den]"
    );
    let original = scratch.path.join("sample.nut");
    let reference = scratch.path.join("reference.nut");
    let mut args: Vec<OsString> = [
        "-hide_banner",
        "-loglevel",
        "info",
        "-nostats",
        "-nostdin",
        "-xerror",
        "-copyts",
        "-seek_timestamp",
        "1",
        "-ss",
        &seek,
        "-noaccurate_seek",
        "-noautorotate",
        "-threads",
        "2",
        "-i",
    ]
    .map(Into::into)
    .into();
    args.extend([
        os(source),
        "-filter_complex_threads".into(),
        "1".into(),
        "-filter_complex".into(),
        graph.into(),
    ]);
    for (label, output) in [("[src]", &original), ("[den]", &reference)] {
        args.extend(
            [
                "-map",
                label,
                "-c:v",
                "ffv1",
                "-threads",
                "1",
                "-level",
                "3",
                "-pix_fmt",
                &format!("+{pixel}"),
                "-fps_mode",
                "passthrough",
                "-noautoscale",
                "-enc_time_base",
                &clock,
                "-f",
                "nut",
                "-n",
            ]
            .map(OsString::from),
        );
        args.push(os(output));
    }
    let output = checked(
        ffmpeg.to_owned(),
        args,
        cancel,
        MEDIA_LIMIT,
        Some(source),
        action,
    )
    .await?;
    let expected_picture = format!(
        "s:{}x{} i:P",
        video.width.unwrap_or_default(),
        video.height.unwrap_or_default()
    );
    let expected_format = format!("fmt:{pixel} ");
    let mut decoded = 0;
    let mut next = sample.start;
    for line in String::from_utf8_lossy(&output.stderr).lines() {
        if !line.contains("Parsed_showinfo_") {
            continue;
        }
        let Some((_, fields)) = line.split_once(" n:") else {
            continue;
        };
        decoded += 1;
        let pts = fields
            .split_once(" pts:")
            .and_then(|(_, value)| value.split_ascii_whitespace().next())
            .and_then(|value| value.parse::<u64>().ok());
        let Some(pts) = pts else {
            return Err(unsupported(
                source,
                "The sample decoder returned an invalid timestamp.",
            ));
        };
        if pts < pts_start || pts >= pts_end {
            continue;
        }
        if next >= sample.end
            || pts != timeline.packets[next].pts
            || !line.contains(&expected_format)
            || !line.contains(&expected_picture)
        {
            return Err(unsupported(
                source,
                "A seek returned different frames, geometry or pixel format than expected.",
            ));
        }
        next += 1;
    }
    if next != sample.end || decoded > frame_limit {
        return Err(unsupported(
            source,
            "The seek did not return the complete sample within its decode window.",
        ));
    }
    Ok((original, reference, decoded))
}

async fn check_clip(
    ffprobe: &Path,
    path: &Path,
    video: &ProbeStream,
    rate: Ratio,
    frames: usize,
    cancel: &watch::Receiver<bool>,
) -> Result<(), AppError> {
    let output = checked(
        ffprobe.to_owned(),
        vec![
            "-v".into(),
            "error".into(),
            "-count_packets".into(),
            "-show_streams".into(),
            "-of".into(),
            "json".into(),
            os(path),
        ],
        cancel,
        PROBE_LIMIT,
        Some(path),
        "Validating the sampled frame pair",
    )
    .await?;
    let parsed = serde_json::from_slice::<ProbeDocument>(&output.stdout).ok();
    let matches = parsed.as_ref().and_then(first_video).is_some_and(|stream| {
        let detected_rate = Ratio::parse(stream.avg_frame_rate.as_deref())
            .or_else(|| Ratio::parse(stream.r_frame_rate.as_deref()));
        stream.codec_name.as_deref() == Some("ffv1")
            && stream.width == video.width
            && stream.height == video.height
            && stream.pix_fmt == video.pix_fmt
            && detected_rate.is_some_and(|r| r.num * rate.den == rate.num * r.den)
            && json_u64(stream.nb_read_packets.as_ref()) == Some(frames as u64)
    });
    if !matches || !output.stderr.is_empty() {
        return Err(error(
            "UTILITY_GRAIN_ALIGNMENT_MISMATCH",
            "The sampled source and denoised reference must preserve the expected frame count, rate and picture format.",
            Some(path),
        ));
    }
    Ok(())
}

fn append_sample_table(
    table: &mut String,
    bytes: &[u8],
    timeline: &Timeline,
    sample: &Sample,
) -> Result<(), &'static str> {
    let mut lines = std::str::from_utf8(bytes)
        .map_err(|_| "Invalid sample table text.")?
        .lines();
    if lines.next() != Some("filmgrn1") {
        return Err("Invalid sample table header.");
    }
    let local_ticks: Vec<_> = (0..sample.end - sample.start)
        .map(|frame| timeline.provider_tick(frame))
        .collect();
    let mut previous = 0;
    let mut best = None;
    while let Some(line) = lines.next() {
        let fields: Vec<_> = line.split_ascii_whitespace().collect();
        let ["E", local_start, local_end, "1", seed, "1"] = fields.as_slice() else {
            return Err("The grain provider returned an unsupported sample table entry.");
        };
        let local_start: u64 = local_start
            .parse()
            .map_err(|_| "Invalid sample start tick.")?;
        let local_end: u64 = local_end.parse().map_err(|_| "Invalid sample end tick.")?;
        let seed: u16 = seed.parse().map_err(|_| "Invalid sample grain seed.")?;
        if local_start != previous || local_end <= local_start {
            return Err("The grain provider returned a gap or overlap within a sample.");
        }
        let begin_frame = local_ticks
            .binary_search(&local_start)
            .map_err(|_| "Sample start does not match a measured frame.")?;
        let end_frame = if local_end == PROVIDER_LAST_TICK {
            local_ticks.len()
        } else {
            local_ticks
                .binary_search(&local_end)
                .map_err(|_| "Sample end does not match a measured frame.")?
        };
        let mut model = Vec::with_capacity(7);
        for expected in ["p", "sY", "sCb", "sCr", "cY", "cCb", "cCr"] {
            let line = lines
                .next()
                .ok_or("The grain provider returned an incomplete model.")?;
            let mut values = line.split_ascii_whitespace();
            if values.next() != Some(expected) || values.any(|value| value.parse::<i16>().is_err())
            {
                return Err("The grain provider returned malformed model parameters.");
            }
            model.push(line);
        }
        previous = local_end;
        // Select the most sustained model, favoring the center on ties.
        let score = (
            end_frame - begin_frame,
            std::cmp::Reverse((begin_frame + end_frame).abs_diff(local_ticks.len())),
        );
        if best
            .as_ref()
            .is_none_or(|(best_score, _, _)| score > *best_score)
        {
            best = Some((score, seed, model));
        }
    }
    if previous != PROVIDER_LAST_TICK {
        return Err("The grain provider did not cover the whole sample.");
    }
    let (_, seed, model) = best.ok_or("The grain provider returned no model.")?;
    let begin = timeline.boundary(sample.region_start);
    let end = timeline.boundary(sample.region_end);
    table.push_str(&format!("E {begin} {end} 1 {seed} 1\n"));
    for line in model {
        table.push_str(line);
        table.push('\n');
    }
    if table.len() > 262144 {
        return Err("The sampled table exceeds the 256 KiB encode limit. Choose fewer clips.");
    }
    Ok(())
}

pub(super) async fn measure(
    source_path: &str,
    table_path: &str,
    sampling: Sampling,
    grav1synth: &Path,
    ffprobe: &Path,
    cancel: &watch::Receiver<bool>,
) -> Result<UtilityResult, AppError> {
    grain_measure::validate_strength(source_path, sampling.strength)?;
    if !matches!(sampling.count, 8 | 16 | 32 | 64 | 128) || sampling.keep_reference {
        return Err(error(
            "UTILITY_GRAIN_SAMPLING_INVALID",
            "Choose 8, 16, 32, 64 or 128 clips. Keeping a complete denoised video requires Full video measurement.",
            Some(Path::new(source_path)),
        ));
    }
    let source = Source::open(valid_absolute(source_path)?)?;
    let output = destination(table_path, &[&source])?;
    let document = probe(ffprobe, &source.path, cancel, false).await?;
    let format = document
        .format
        .as_ref()
        .and_then(|format| format.format_name.as_deref());
    let video = first_video(&document).filter(|video| {
        matches!(format, Some("matroska,webm" | "mov,mp4,m4a,3gp,3g2,mj2"))
            && matches!(video.codec_name.as_deref(), Some("h264" | "hevc" | "av1" | "ffv1"))
            && matches!(video.pix_fmt.as_deref(), Some("yuv420p" | "yuv420p10le"))
            && matches!(video.field_order.as_deref(), None | Some("unknown" | "progressive"))
            && video.width.is_some_and(|width| width >= 64)
            && video.height.is_some_and(|height| height >= 64)
            && video.disposition.get("attached_pic").copied().unwrap_or_default() == 0
    }).ok_or_else(|| unsupported(
        &source.path,
        "Use progressive H.264, HEVC, AV1 or FFV1 in MKV or MP4 with 8- or 10-bit 4:2:0 video at least 64×64.",
    ))?;
    let input = SampleInput {
        path: &source.path,
        stream: video,
        timeline: packet_timeline(ffprobe, &source.path, video, cancel).await?,
    };
    let timeline = &input.timeline;
    let plan = timeline
        .sample_plan(usize::from(sampling.count))
        .map_err(|reason| unsupported(&source.path, reason))?;
    let frames: usize = plan.iter().map(|sample| sample.end - sample.start).sum();
    progress::grain_sample_estimate(
        video.width.unwrap_or_default(),
        video.height.unwrap_or_default(),
        frames as u64,
    );
    let ffmpeg = tool("ffmpeg", "Sampled grain measurement").await?;
    // Literal zeros select legacy temporal defaults in hqdn3d. Use a near-zero
    // temporal setting and create a fresh filter for each independent clip.
    let strength = sampling.strength;
    let filter = format!(
        "hqdn3d={strength}:{}:0.000001:0.000001",
        f64::from(strength) * 0.75
    );
    let mut table = String::from("filmgrn1\n");
    let mut decoded = 0;
    for (index, sample) in plan.iter().enumerate() {
        check_cancel(cancel)?;
        source.verify()?;
        let clip = format!("grain sample {} of {}", index + 1, plan.len());
        let scratch = Scratch::create("grain-sample")?;
        let (original, reference, clip_decoded) = write_clip(
            &ffmpeg,
            &input,
            sample,
            &filter,
            &scratch,
            cancel,
            &format!("Seeking and denoising {clip}"),
        )
        .await?;
        decoded += clip_decoded;
        for clip in [&original, &reference] {
            check_clip(
                ffprobe,
                clip,
                video,
                timeline.rate,
                sample.end - sample.start,
                cancel,
            )
            .await?;
        }
        let measurement = scratch.path.join("measured.tbl");
        let result = checked(
            grav1synth.to_owned(),
            vec![
                "diff".into(),
                os(&original),
                os(&reference),
                "--output".into(),
                os(&measurement),
            ],
            cancel,
            MEDIA_LIMIT,
            Some(&source.path),
            &format!("Measuring {clip}"),
        )
        .await?;
        if String::from_utf8_lossy(&result.stderr).contains("did not have equal frame counts") {
            return Err(error(
                "UTILITY_GRAIN_ALIGNMENT_MISMATCH",
                "The grain provider decoded unequal sample and reference lengths.",
                Some(&source.path),
            ));
        }
        let (bytes, _) = read_grain_table(&measurement)?;
        append_sample_table(&mut table, &bytes, timeline, sample)
            .map_err(|reason| error("UTILITY_GRAIN_TABLE_INVALID", reason, Some(&source.path)))?;
    }

    let timing = grain_table_timing(table.as_bytes())
        .map_err(|reason| error("UTILITY_GRAIN_TABLE_INVALID", reason, Some(&source.path)))?;
    let frame_count = timeline.packets.len();
    if timing.segments != u32::from(sampling.count)
        || timing.start != 0
        || timing.end != timeline.boundary(frame_count)
    {
        return Err(error(
            "UTILITY_GRAIN_TABLE_INVALID",
            "The sampled table does not cover the source duration.",
            Some(&source.path),
        ));
    }
    check_cancel(cancel)?;
    let source_fingerprint = fingerprint(&source)?;
    let mut temporary = Temporary::create(&output, &nonce("sampled-grain-table"))?;
    temporary
        .clone_file()?
        .write_all(table.as_bytes())
        .map_err(|cause| {
            error(
                "OUTPUT_WRITE_FAILED",
                cause.to_string(),
                Some(&temporary.path),
            )
        })?;
    temporary.flush_nonempty_async().await?;
    let (saved, _) = read_grain_table(&temporary.path)?;
    if saved != table.as_bytes() {
        return Err(error(
            "UTILITY_GRAIN_TABLE_INVALID",
            "The saved grain table differs from the assembled sample table.",
            Some(&temporary.path),
        ));
    }
    source.verify()?;
    check_cancel(cancel)?;
    temporary.publish(&output)?;
    temporary.cleanup()?;
    let coverage = 100.0 * frames as f64 / frame_count as f64;
    Ok(UtilityResult::GrainTable(GrainTableResult {
        output_path: output.to_string_lossy().into_owned(),
        denoised_output_path: None,
        size_bytes: Some(table.len().to_string()),
        segment_count: timing.segments,
        source_fingerprints: vec![source_fingerprint],
        message: format!("Measured {frames} of {frame_count} frames ({coverage:.1}%) in {} clips and wrote a full-duration grain table.", plan.len()),
        diagnostics: vec![
            format!("Source frames passed to the sample filters, including seek preroll: {decoded}."),
            "Each section uses its sample's most sustained model. Grain changes can be missed within and between clips. Timed tables work with Film Grain Apply and standalone AOM.".into(),
        ],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn film_clock(frames: usize) -> Timeline {
        Timeline {
            rate: Ratio {
                num: 24000,
                den: 1001,
            },
            time_base: Ratio { num: 1, den: 1000 },
            packets: (0..frames)
                .map(|frame| Packet {
                    pts: (frame as u64 * 1001 + 12) / 24,
                    duration: 42,
                    key: frame % 36 == 0,
                })
                .collect(),
        }
    }

    #[test]
    fn fractional_packet_clock_and_balanced_nonoverlapping_plan() {
        let mut timeline = film_clock(578);
        timeline.packets.swap(6, 7); // B-frame packet reordering.
        timeline.validate().unwrap();
        let plan = timeline.sample_plan(8).unwrap();
        assert_eq!(plan[0].region_start, 0);
        assert_eq!(plan[7].region_end, 578);
        assert!(plan.iter().all(|sample| sample.end - sample.start == 24));
        assert!(
            plan.windows(2)
                .all(|pair| pair[0].end < pair[1].start
                    && pair[0].region_end == pair[1].region_start)
        );
        assert_eq!(timeline.boundary(578), 241_080_000);
        assert!(film_clock(383).sample_plan(8).is_err());
        timeline.packets[367].pts += 8;
        assert!(timeline.validate().is_err());
    }

    #[test]
    fn remapping_rejects_local_gaps_and_off_grid_changes() {
        let timeline = film_clock(600);
        let sample = &timeline.sample_plan(8).unwrap()[0];
        let model =
            "\tp 0 6 0 8 1 1 0 0 0 0 0 0\n\tsY 0\n\tsCb 0\n\tsCr 0\n\tcY\n\tcCb 0\n\tcCr 0\n";
        let tick = timeline.provider_tick(7);
        let raw = format!(
            "filmgrn1\nE 0 {tick} 1 50 1\n{model}E {tick} {PROVIDER_LAST_TICK} 1 87 1\n{model}"
        );
        let mut table = String::from("filmgrn1\n");
        append_sample_table(&mut table, raw.as_bytes(), &timeline, sample).unwrap();
        assert_eq!(
            table,
            format!(
                "filmgrn1\nE 0 {} 1 87 1\n{model}",
                timeline.boundary(sample.region_end)
            )
        );
        for bad in [
            raw.replace(&format!("E {tick}"), &format!("E {}", tick + 1)),
            raw.replace(&tick.to_string(), &(tick + 1).to_string()),
            raw.replace("\tcCr 0\n", ""),
        ] {
            assert!(
                append_sample_table(&mut String::new(), bad.as_bytes(), &timeline, sample).is_err()
            );
        }
    }
}
