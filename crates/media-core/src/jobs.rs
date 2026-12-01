use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::AppError;

/// A job owns this selection; later changes to the inspector cannot alter it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RemuxRequest {
    pub input_path: String,
    pub output_path: String,
    pub stream_indices: Vec<u32>,
}

/// A track from another source; indices are local to its input file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExternalTrack {
    pub input_path: String,
    pub stream_index: u32,
    /// Omission preserves the original track without conversion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub audio: Option<ExternalAudioSettings>,
    /// Per-track presentation shift; positive values delay this track.
    #[serde(default, skip_serializing_if = "is_zero_offset")]
    #[ts(optional, as = "Option<_>")]
    pub offset_milliseconds: i32,
    /// Omission copies the selected subtitle without changing its format.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub subtitle_mode: Option<crate::SubtitleMode>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<_>")]
    pub subtitle_burn_in: bool,
    /// None preserves each tag/disposition; empty title or language clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub default: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub forced: Option<bool>,
}

/// Overrides for a selected track in the primary video source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EncodeTrackOverride {
    pub stream_index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub default: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub forced: Option<bool>,
}

/// Explicit output ordering; an omitted input path denotes the primary source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EncodeTrackRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub input_path: Option<String>,
    pub stream_index: u32,
}

/// Audio conversion for an external track. Its containing selection owns the
/// source identity and stream index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExternalAudioSettings {
    pub codec: AudioCodec,
    #[serde(default = "default_audio_bitrate")]
    pub bitrate_kbps: u16,
    #[serde(default)]
    pub channels: AudioChannels,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub gain: Option<AudioGain>,
    /// Measured two-pass normalization, performed over the immutable job span.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub normalization: Option<crate::AudioNormalization>,
}

fn is_encode_video_mode(mode: &VideoMode) -> bool {
    *mode == VideoMode::Encode
}

fn is_zero_offset(value: &i32) -> bool {
    *value == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OutputMetadata {
    /// Omission inherits the selected donor; an empty value clears the tag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub language: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EncodeSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub encoding_preferences: Option<crate::EncodingPreferences>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub hdr_metadata: Option<crate::HdrMetadataSettings>,
    /// Encode the selected video, copy it unchanged, or produce audio-only output.
    #[serde(default, skip_serializing_if = "is_encode_video_mode")]
    #[ts(optional, as = "Option<_>")]
    pub video_mode: VideoMode,
    /// Additional audio, subtitles and attachments; picture processing stays
    /// with the primary video. Metadata and chapter donors are selected below.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<_>")]
    pub external_tracks: Vec<ExternalTrack>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<_>")]
    pub track_overrides: Vec<EncodeTrackOverride>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<_>")]
    pub track_order: Vec<EncodeTrackRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub metadata_source_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub chapters_source_path: Option<String>,
    /// False selects the source UI's None donor. Omission preserves old jobs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub copy_metadata: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub copy_chapters: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output_metadata: Option<OutputMetadata>,
    /// A real QuickTime tmcd data stream copied only into a final MOV file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mov_timecode_track: Option<EncodeTrackRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<crate::EncoderParameter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub temporal: Option<crate::TemporalSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub av1an_options: Option<crate::Av1anOptions>,
    /// Explicit encoded video format. Omission keeps the historical encoder default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output_pixel_format: Option<crate::Av1anPixelFormat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub av1an_grain: Option<crate::Av1anGrainSettings>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<_>")]
    pub av1an_filters: Vec<String>,
    /// Source rows are opaque FFmpeg graphs, with source per-chunk semantics.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<_>")]
    pub source_filters: bool,
    /// Omission preserves constant-quality encoding and old saved jobs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub rate_control: Option<VideoRateControl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tone_map: Option<crate::ToneMapSettings>,
    /// Zero-based start and exclusive end frames. Omission retains the full source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub trim: Option<VideoTrim>,
    /// Apply the fork's packet-granular copied-track seek window. This does not enable trimming.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<_>")]
    pub source_trim: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subtitles: Vec<crate::SubtitleTrackSettings>,
    /// Per-source framing, applied before video encoding.
    #[serde(default)]
    pub framing: VideoFraming,
    /// Per-source-track overrides; omitted selected audio streams are copied.
    #[serde(default)]
    pub audio: Vec<AudioTrackSettings>,
    #[serde(default)]
    pub backend: EncodeBackend,
    #[serde(default)]
    pub encoder: VideoEncoder,
    #[serde(default = "default_workers")]
    pub workers: u8,
    pub video_stream_index: u32,
    /// An embedded cover picture (`attached_pic`) to keep. It is not one of the
    /// selected streams: Matroska stores it as an attachment and MP4 as its
    /// cover. Other containers leave it out with a log line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cover_stream_index: Option<u32>,
    /// NVENC constant-QP mode. Omission preserves the historical CRF/CQ mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub constant_quantizer: Option<u8>,
    /// Compatibility-only former hardware profile marker. Historical jobs
    /// remain readable; active hardware video encoding is unsupported.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<_>")]
    pub source_nvenc_quality: bool,
    pub crf: u8,
    pub preset: u8,
    /// Explicit codec lossless mode. Omission keeps historical lossy behavior.
    #[serde(default)]
    pub lossless: bool,
    /// SVT CRF in quarter-step units (4 = 1.00, 280 = 70.00).
    /// Omission keeps the legacy integer `crf` field authoritative.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub svt_crf_quarter_steps: Option<u16>,
    /// SVT preset override including research presets below zero.
    /// Omission keeps the legacy non-negative `preset` field authoritative.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub svt_preset: Option<i8>,
    /// AV1 grain synthesis strength; zero leaves synthesis disabled.
    #[serde(default)]
    pub film_grain: u8,
    /// 5fish's paired anime controls; never passed to another SVT build.
    #[serde(default)]
    pub lineart_psy_bias: u8,
    #[serde(default)]
    pub texture_psy_bias: u8,
    #[serde(default)]
    pub hdr_tune: HdrTune,
    /// Explicit consent to discard dynamic HDR metadata for an HDR10 base layer.
    #[serde(default)]
    pub hdr10_fallback: bool,
}

impl Default for EncodeSettings {
    fn default() -> Self {
        Self {
            encoding_preferences: None,
            constant_quantizer: None,
            source_nvenc_quality: false,
            hdr_metadata: None,
            video_mode: VideoMode::Encode,
            external_tracks: Vec::new(),
            track_overrides: Vec::new(),
            track_order: Vec::new(),
            metadata_source_path: None,
            chapters_source_path: None,
            copy_metadata: None,
            copy_chapters: None,
            output_metadata: None,
            mov_timecode_track: None,
            temporal: None,
            parameters: Vec::new(),
            av1an_options: None,
            output_pixel_format: None,
            av1an_grain: None,
            av1an_filters: Vec::new(),
            source_filters: false,
            rate_control: None,
            tone_map: None,
            trim: None,
            source_trim: false,
            subtitles: Vec::new(),
            framing: VideoFraming::default(),
            audio: Vec::new(),
            backend: EncodeBackend::default(),
            encoder: VideoEncoder::default(),
            workers: default_workers(),
            video_stream_index: 0,
            cover_stream_index: None,
            crf: 30,
            preset: 4,
            lossless: false,
            svt_crf_quarter_steps: None,
            svt_preset: None,
            film_grain: 0,
            lineart_psy_bias: 0,
            texture_psy_bias: 0,
            hdr_tune: HdrTune::default(),
            hdr10_fallback: false,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum VideoMode {
    #[default]
    Encode,
    Copy,
    Drop,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ResizeMode {
    #[default]
    Fit,
    Height,
    Width,
    Percent,
    Exact,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ResizeFill {
    #[default]
    Pad,
    Crop,
    Stretch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct ResizeSettings {
    pub mode: ResizeMode,
    pub width: u32,
    pub height: u32,
    pub percent: u32,
    pub fill: ResizeFill,
    pub modulus: u32,
    pub allow_upscale: bool,
    pub correct_aspect: bool,
}

impl Default for ResizeSettings {
    fn default() -> Self {
        Self {
            mode: ResizeMode::Fit,
            width: 1920,
            height: 1080,
            percent: 50,
            fill: ResizeFill::Pad,
            modulus: 2,
            allow_upscale: false,
            correct_aspect: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BorderRatio {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VideoFraming {
    /// Source-relative resize intent; takes precedence over legacy resize_width.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub resize: Option<ResizeSettings>,
    /// Pad to a target display ratio after resizing, before explicit borders.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub border_ratio: Option<BorderRatio>,
    #[serde(default)]
    pub crop: CropSettings,
    /// Keep the cropped dimensions when omitted; otherwise preserve their aspect ratio.
    #[serde(default)]
    pub resize_width: Option<u32>,
    /// Black pixels added after cropping and resizing the content.
    #[serde(default)]
    pub borders: BorderSettings,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BorderSettings {
    #[serde(default)]
    pub top: u32,
    #[serde(default)]
    pub right: u32,
    #[serde(default)]
    pub bottom: u32,
    #[serde(default)]
    pub left: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CropSettings {
    #[serde(default)]
    pub top: u32,
    #[serde(default)]
    pub right: u32,
    #[serde(default)]
    pub bottom: u32,
    #[serde(default)]
    pub left: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AudioCodec {
    #[default]
    Copy,
    Opus,
    Aac,
    Flac,
    Mp3,
    Vorbis,
    Eac3,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AudioChannels {
    #[default]
    Preserve,
    Mono,
    Stereo,
    Surround51,
    Surround71,
    /// A numeric source grid value with an explicit, non-guessing layout policy.
    Explicit {
        count: u8,
        layout: AudioChannelLayoutPolicy,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AudioChannelLayoutPolicy {
    /// Retain the probed source speaker layout; count must match the source.
    Source,
    /// Named mono/stereo/5.1/7.1 conversion; other counts require Source.
    Standard,
    /// Use the installed FFmpeg encoder's count default, qualified before execution.
    FfmpegDefault,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AudioTrackSettings {
    pub stream_index: u32,
    pub codec: AudioCodec,
    #[serde(default = "default_audio_bitrate")]
    pub bitrate_kbps: u16,
    #[serde(default)]
    pub channels: AudioChannels,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub gain: Option<AudioGain>,
    /// Measured two-pass normalization, performed over the immutable job span.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub normalization: Option<crate::AudioNormalization>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "mode",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum VideoRateControl {
    Bitrate {
        bitrate_kbps: u32,
        two_pass: bool,
    },
    TargetSize {
        target_size_mib: u32,
    },
    /// Source UI MB is binary MiB; retain its exact tenth without floats.
    TargetSizeDecimal {
        target_size_tenths_mb: u32,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VideoTimeTrim {
    pub start_milliseconds: u32,
    pub end_milliseconds: u32,
    #[serde(default, skip_serializing_if = "decode_from_start")]
    #[ts(optional, as = "Option<_>")]
    pub seek_strategy: VideoSeekStrategy,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum VideoSeekStrategy {
    InputSeek,
    #[default]
    DecodeFromStart,
}

fn decode_from_start(value: &VideoSeekStrategy) -> bool {
    *value == VideoSeekStrategy::DecodeFromStart
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VideoTrim {
    #[serde(default)]
    pub start_frame: u32,
    #[serde(default)]
    pub end_frame_exclusive: u32,
    /// Presence selects time boundaries; omission preserves historical frame
    /// interval jobs and their serialized representation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub time: Option<VideoTimeTrim>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AudioGain {
    pub tenths_db: i16,
    /// Present for an applied measurement; manual gain has no measurement claim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_fingerprint: Option<String>,
}

fn default_audio_bitrate() -> u16 {
    128
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum EncodeBackend {
    #[default]
    Standalone,
    Av1an,
}

impl<'de> Deserialize<'de> for EncodeBackend {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // Keep the old workflow name readable without advertising it in the
        // generated frontend contract. New history uses the canonical name.
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        enum Wire {
            #[serde(alias = "svtAv1")]
            Standalone,
            Av1an,
        }
        Ok(match Wire::deserialize(deserializer)? {
            Wire::Standalone => Self::Standalone,
            Wire::Av1an => Self::Av1an,
        })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum VideoEncoder {
    #[default]
    SvtAv1,
    SvtAv1FiveFish,
    SvtAv1Hdr,
    X264,
    X265,
    Vp9,
    AomAv1,
    X265Standalone,
    VpxStandalone,
    /// Compatibility-only historical token; hardware encoding is unsupported.
    H264Nvenc,
    /// Compatibility-only historical token; hardware encoding is unsupported.
    HevcNvenc,
}

impl VideoEncoder {
    pub fn is_hardware(self) -> bool {
        matches!(self, Self::H264Nvenc | Self::HevcNvenc)
    }
    pub fn require_cpu_encoding(self) -> Result<(), AppError> {
        if self.is_hardware() {
            Err(AppError::new(
                "HARDWARE_ENCODING_UNSUPPORTED",
                format!(
                    "Jesses supports CPU video encoding only. {} is retained only to read historical jobs; choose a CPU encoder for a new encode.",
                    self.name()
                ),
                None,
            ))
        } else {
            Ok(())
        }
    }
    pub fn is_svt(self) -> bool {
        matches!(self, Self::SvtAv1 | Self::SvtAv1FiveFish | Self::SvtAv1Hdr)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::SvtAv1 => "SVT-AV1",
            Self::SvtAv1FiveFish => "SVT-AV1 5fish",
            Self::SvtAv1Hdr => "SVT-AV1-HDR",
            Self::X264 => "x264",
            Self::X265 => "x265",
            Self::Vp9 => "VP9",
            Self::AomAv1 => "AOM AV1",
            Self::X265Standalone => "x265 standalone",
            Self::VpxStandalone => "VPX VP9",
            Self::H264Nvenc => "NVIDIA NVENC H.264",
            Self::HevcNvenc => "NVIDIA NVENC HEVC",
        }
    }

    pub fn is_ffmpeg(self) -> bool {
        matches!(self, Self::X265 | Self::Vp9)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum HdrTune {
    #[default]
    VisualQuality,
    FilmGrain,
}

pub const MAX_WORKERS: u8 = 64;

pub(crate) fn default_workers() -> u8 {
    2
}

/// Used by individual jobs, reviewed batches and saved requests. Reject fields
/// from other operations rather than accepting them as an encode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EncodeRequest {
    pub source: RemuxRequest,
    pub settings: EncodeSettings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum JobState {
    Queued,
    Preparing,
    Running,
    Paused,
    Finalizing,
    Succeeded,
    Canceling,
    Stopping,
    Stopped,
    Canceled,
    Failed,
    Interrupted,
}

impl JobState {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Succeeded | Self::Canceled | Self::Failed | Self::Interrupted | Self::Stopped
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum RecoveryPhase {
    Encoding,
    Finalizing,
}

/// Display information and a workspace locator; runtime manifests authorize reuse.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Av1anRecovery {
    pub workspace: String,
    pub phase: RecoveryPhase,
    #[ts(type = "number")]
    pub completed_frames: u64,
    #[ts(type = "number")]
    pub total_frames: u64,
}

/// Fully verified whole-phase checkpoints for the standalone encoder pipeline.
/// A checkpoint never claims partial-frame continuation: an interrupted phase
/// is rerun from its last completed boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum StandaloneRecoveryPhase {
    PassOneComplete,
    VideoComplete,
    TimingWrapComplete,
    Finalizing,
}

/// Display information and a workspace locator; the runtime manifest remains
/// the authority for source, tool, settings, plan and artifact identities.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StandaloneRecovery {
    pub workspace: String,
    pub phase: StandaloneRecoveryPhase,
    #[ts(type = "number")]
    pub completed_frames: u64,
    #[ts(type = "number")]
    pub total_frames: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EncoderProgress {
    #[ts(type = "number")]
    pub frames: u64,
    #[ts(type = "number | null")]
    pub total_frames: Option<u64>,
    pub percent: Option<f64>,
    pub fps: Option<f64>,
    pub bitrate_kbps: Option<f64>,
    #[ts(type = "number | null")]
    pub size_bytes: Option<u64>,
    #[ts(type = "number | null")]
    pub estimated_size_bytes: Option<u64>,
    #[ts(type = "number | null")]
    pub elapsed_seconds: Option<u64>,
    #[ts(type = "number | null")]
    pub eta_seconds: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct JobSnapshot {
    pub id: String,
    pub state: JobState,
    pub request: RemuxRequest,
    /// Present only for multi-source remux. The ordinary request is a display
    /// summary; this mapping is the immutable execution authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub mux_request: Option<crate::MuxRequest>,
    #[serde(default)]
    pub encode_settings: Option<EncodeSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub edited_command: Option<crate::EditedCommand>,
    #[serde(default)]
    pub recovery: Option<Av1anRecovery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub standalone_recovery: Option<StandaloneRecovery>,
    /// Unique input file bytes observed when execution starts, as decimal text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub input_size_bytes: Option<String>,
    /// Verified output file bytes captured only after successful publication.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub output_size_bytes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub encoder_progress: Option<EncoderProgress>,
    pub progress_seconds: Option<f64>,
    pub duration_seconds: Option<f64>,
    /// Sequence of the first retained line, including after history is compacted.
    #[serde(default)]
    #[ts(type = "number")]
    pub log_start_sequence: u64,
    pub logs: Vec<String>,
    pub error: Option<AppError>,
    pub log_path: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_history_is_not_resumable_and_new_recovery_survives_round_trip() {
        let mut snapshot: JobSnapshot = serde_json::from_str(
            r#"{
            "id":"saved-job","state":"interrupted",
            "request":{"inputPath":"source.mkv","outputPath":"output.mkv","streamIndices":[0]},
            "encodeSettings":null,"progressSeconds":null,"durationSeconds":null,
            "logs":[],"error":null,"logPath":null
        }"#,
        )
        .unwrap();
        assert_eq!(snapshot.recovery, None);
        assert_eq!(snapshot.standalone_recovery, None);
        assert_eq!(snapshot.mux_request, None);
        assert_eq!(snapshot.input_size_bytes, None);
        assert_eq!(snapshot.output_size_bytes, None);
        assert_eq!(snapshot.log_start_sequence, 0);
        assert!(
            serde_json::to_value(&snapshot)
                .unwrap()
                .get("muxRequest")
                .is_none()
        );
        snapshot.state = JobState::Stopped;
        snapshot.recovery = Some(Av1anRecovery {
            workspace: "owned-work".into(),
            phase: RecoveryPhase::Finalizing,
            completed_frames: 240,
            total_frames: 240,
        });
        assert_eq!(
            serde_json::from_value::<JobSnapshot>(serde_json::to_value(&snapshot).unwrap())
                .unwrap(),
            snapshot
        );
        snapshot.recovery = None;
        snapshot.standalone_recovery = Some(StandaloneRecovery {
            workspace: "owned-standalone-work".into(),
            phase: StandaloneRecoveryPhase::TimingWrapComplete,
            completed_frames: 240,
            total_frames: 240,
        });
        assert_eq!(
            serde_json::from_value::<JobSnapshot>(serde_json::to_value(&snapshot).unwrap())
                .unwrap(),
            snapshot
        );
        assert!(JobState::Stopped.is_terminal());
        assert!(!JobState::Stopping.is_terminal());
    }

    #[test]
    fn framing_defaults_preserve_old_history_and_per_file_wire_contracts() {
        let old_settings: EncodeSettings =
            serde_json::from_str(r#"{"videoStreamIndex":0,"crf":30,"preset":4}"#).unwrap();
        let old_input: crate::BatchEncodeInput = serde_json::from_str(
            r#"{"inputPath":"source.mkv","streamIndices":[0],"videoStreamIndex":0}"#,
        )
        .unwrap();
        assert_eq!(old_settings.framing, VideoFraming::default());
        assert_eq!(old_input.framing, VideoFraming::default());
        assert_eq!(
            serde_json::from_str::<VideoFraming>("{}").unwrap(),
            VideoFraming::default()
        );
        let framing: VideoFraming =
            serde_json::from_str(r#"{"crop":{"left":16,"right":8},"resizeWidth":960}"#).unwrap();
        assert_eq!(framing.crop.top, 0);
        assert_eq!(framing.crop.bottom, 0);
        assert_eq!(framing.resize_width, Some(960));
        assert_eq!(framing.borders, BorderSettings::default());
        let framing: VideoFraming = serde_json::from_str(
            r#"{"crop":{"left":16,"right":8},"resizeWidth":960,"borders":{"top":8,"left":16}}"#,
        )
        .unwrap();
        assert_eq!(framing.borders.top, 8);
        assert_eq!(framing.borders.left, 16);
        assert_eq!(framing.borders.right, 0);
        assert_eq!(framing.borders.bottom, 0);
        let settings = EncodeSettings {
            framing,
            ..old_settings
        };
        let input = crate::BatchEncodeInput {
            framing,
            ..old_input
        };
        assert_eq!(
            serde_json::from_value::<EncodeSettings>(serde_json::to_value(&settings).unwrap())
                .unwrap(),
            settings
        );
        assert_eq!(
            serde_json::from_value::<crate::BatchEncodeInput>(
                serde_json::to_value(&input).unwrap()
            )
            .unwrap(),
            input
        );
        for malformed in [
            r#"{"resizeWidth":-2}"#,
            r#"{"resizeWidth":128.5}"#,
            r#"{"resizeWidth":4294967296}"#,
            r#"{"crop":{"left":-2}}"#,
            r#"{"crop":{"top":2.5}}"#,
            r#"{"borders":{"left":-2}}"#,
            r#"{"borders":{"top":2.5}}"#,
            r#"{"borders":{"bottom":4294967296}}"#,
        ] {
            assert!(
                serde_json::from_str::<VideoFraming>(malformed).is_err(),
                "{malformed}"
            );
        }
    }
    #[test]
    fn audio_defaults_and_overrides_survive_old_and_new_snapshots() {
        let old: crate::BatchEncodeInput = serde_json::from_str(
            r#"{"inputPath":"source.mkv","streamIndices":[0,1],"videoStreamIndex":0}"#,
        )
        .unwrap();
        assert!(old.audio.is_empty());
        let track: AudioTrackSettings =
            serde_json::from_str(r#"{"streamIndex":4,"codec":"opus"}"#).unwrap();
        assert_eq!(track.bitrate_kbps, 128);
        assert_eq!(track.channels, AudioChannels::Preserve);
        let settings = EncodeSettings {
            audio: vec![track],
            ..Default::default()
        };
        let wire = serde_json::to_value(&settings).unwrap();
        assert_eq!(wire["audio"][0]["codec"], "opus");
        assert_eq!(
            serde_json::from_value::<EncodeSettings>(wire).unwrap(),
            settings
        );
    }
    #[test]
    fn older_history_defaults_to_standalone_without_hdr_metadata_loss_or_added_grain() {
        let old: EncodeSettings =
            serde_json::from_str(r#"{"videoStreamIndex":2,"crf":26,"preset":6}"#).unwrap();
        assert_eq!(
            old,
            EncodeSettings {
                video_stream_index: 2,
                crf: 26,
                preset: 6,
                ..Default::default()
            }
        );
        let new = EncodeSettings {
            backend: EncodeBackend::Av1an,
            workers: 3,
            film_grain: 8,
            hdr10_fallback: true,
            ..old
        };
        let saved = serde_json::to_value(&new).unwrap();
        assert_eq!(saved["backend"], "av1an");
        assert_eq!(saved["hdr10Fallback"], true);
        assert_eq!(
            serde_json::from_value::<EncodeSettings>(saved).unwrap(),
            new
        );
    }

    #[test]
    fn legacy_standalone_backend_and_new_encoder_round_trip_without_ambiguity() {
        let old: EncodeSettings = serde_json::from_str(
            r#"{"backend":"svtAv1","videoStreamIndex":0,"crf":30,"preset":4}"#,
        )
        .unwrap();
        assert_eq!(old.backend, EncodeBackend::Standalone);
        assert_eq!(old.encoder, VideoEncoder::SvtAv1);
        let settings = EncodeSettings {
            encoder: VideoEncoder::X264,
            crf: 23,
            preset: 5,
            ..old
        };
        let value = serde_json::to_value(&settings).unwrap();
        assert_eq!(value["backend"], "standalone");
        assert_eq!(value["encoder"], "x264");
        assert_eq!(
            serde_json::from_value::<EncodeSettings>(value).unwrap(),
            settings
        );
    }

    #[test]
    fn fork_identity_and_tuning_survive_history_round_trip() {
        for (encoder, wire) in [
            (VideoEncoder::SvtAv1FiveFish, "svtAv1FiveFish"),
            (VideoEncoder::SvtAv1Hdr, "svtAv1Hdr"),
        ] {
            let settings = EncodeSettings {
                encoder,
                lineart_psy_bias: if encoder == VideoEncoder::SvtAv1FiveFish {
                    5
                } else {
                    0
                },
                texture_psy_bias: if encoder == VideoEncoder::SvtAv1FiveFish {
                    4
                } else {
                    0
                },
                hdr_tune: if encoder == VideoEncoder::SvtAv1Hdr {
                    HdrTune::FilmGrain
                } else {
                    HdrTune::VisualQuality
                },
                ..Default::default()
            };
            let value = serde_json::to_value(&settings).unwrap();
            assert_eq!(value["encoder"], wire);
            assert_eq!(
                serde_json::from_value::<EncodeSettings>(value).unwrap(),
                settings
            );
        }
    }
}
