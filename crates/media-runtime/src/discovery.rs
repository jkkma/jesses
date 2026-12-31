use std::{
    env,
    ffi::OsString,
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};

use media_core::{ToolInfo, VideoEncoder};

use crate::bundled_tools::{self, Av1anWithRuntime};

#[derive(Clone, Copy)]
struct ToolSpec {
    id: &'static str,
    name: &'static str,
    executables: &'static [&'static str],
    version_arg: &'static str,
}

const HDR_PROVIDER_NAME: &str = "SVT-AV1-HDR";
const HDR_MANAGED_DIRECTORY: &str = "svt-av1-hdr";
const LOCATION_TIMEOUT: Duration = Duration::from_secs(5);
const PATH_TIMEOUT_DETAIL: &str = "Tool discovery timed out while checking PATH. Check for inaccessible tool directories and try again.";

const TOOLS: [ToolSpec; 12] = [
    ToolSpec {
        id: "ffmpeg",
        name: "FFmpeg",
        executables: &["ffmpeg"],
        version_arg: "-version",
    },
    ToolSpec {
        id: "ffprobe",
        name: "FFprobe",
        executables: &["ffprobe"],
        version_arg: "-version",
    },
    ToolSpec {
        id: "svt-av1",
        name: "SVT-AV1",
        executables: &["SvtAv1EncApp", "svtav1encapp"],
        version_arg: "--version",
    },
    ToolSpec {
        id: "av1an",
        name: "av1an",
        executables: &["av1an"],
        version_arg: "--version",
    },
    ToolSpec {
        id: "x264",
        name: "x264",
        executables: &["x264"],
        version_arg: "--version",
    },
    ToolSpec {
        id: "svt-av1-5fish",
        name: "SVT-AV1 5fish",
        executables: &["SvtAv1EncApp-5fish"],
        version_arg: "--version",
    },
    ToolSpec {
        id: "svt-av1-hdr",
        name: HDR_PROVIDER_NAME,
        executables: &["SvtAv1EncApp-HDR"],
        version_arg: "--version",
    },
    ToolSpec {
        id: "aomenc",
        name: "AOM AV1 encoder",
        executables: &["aomenc"],
        // aomenc deliberately has no version switch; help identifies the CLI
        // and is also the capability surface checked again at job startup.
        version_arg: "--help",
    },
    ToolSpec {
        id: "vpxenc",
        name: "VPX encoder",
        executables: &["vpxenc"],
        version_arg: "--help",
    },
    ToolSpec {
        id: "x265",
        name: "x265 standalone",
        executables: &["x265"],
        version_arg: "--version",
    },
    ToolSpec {
        id: "mkvmerge",
        name: "MKVToolNix mkvmerge",
        executables: &["mkvmerge"],
        version_arg: "--version",
    },
    ToolSpec {
        id: "grav1synth",
        name: "grav1synth",
        executables: &["grav1synth"],
        // The pinned development commit retains the released version number.
        // The preset listing is its useful capability and identity surface.
        version_arg: "presets",
    },
];

fn tool_encoder(id: &str) -> Option<VideoEncoder> {
    match id {
        "svt-av1" => Some(VideoEncoder::SvtAv1),
        "svt-av1-5fish" => Some(VideoEncoder::SvtAv1FiveFish),
        "svt-av1-hdr" => Some(VideoEncoder::SvtAv1Hdr),
        "x264" => Some(VideoEncoder::X264),
        "aomenc" => Some(VideoEncoder::AomAv1),
        "vpxenc" => Some(VideoEncoder::VpxStandalone),
        "x265" => Some(VideoEncoder::X265Standalone),
        _ => None,
    }
}

fn fork_config(encoder: VideoEncoder) -> Option<(&'static str, &'static str, &'static str)> {
    match encoder {
        VideoEncoder::SvtAv1 => Some(("JESSES_SVT_AV1", HDR_MANAGED_DIRECTORY, "SvtAv1EncApp")),
        VideoEncoder::SvtAv1FiveFish => Some((
            "JESSES_SVT_AV1_5FISH",
            "svt-av1-5fish",
            "SvtAv1EncApp-5fish",
        )),
        VideoEncoder::SvtAv1Hdr => Some((
            "JESSES_SVT_AV1_HDR",
            HDR_MANAGED_DIRECTORY,
            "SvtAv1EncApp-HDR",
        )),
        _ => None,
    }
}

/// The managed location is per user; each fork retains its upstream filename in
/// a separate directory so av1an can receive a job-specific PATH.
pub(crate) fn managed_encoder_path(encoder: VideoEncoder) -> Result<Option<PathBuf>, String> {
    let Some((_, directory, _)) = fork_config(encoder) else {
        return Ok(None);
    };
    #[cfg(windows)]
    let base = env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base =
        env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Application Support"));
    #[cfg(all(unix, not(target_os = "macos")))]
    let base = env::var_os("XDG_DATA_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")));
    let Some(base) = base else { return Ok(None) };
    if !base.is_absolute() {
        return Err("The user data directory for managed encoders must be absolute.".into());
    }
    Ok(Some(base.join("jesses/tools").join(directory).join(
        if cfg!(windows) {
            "SvtAv1EncApp.exe"
        } else {
            "SvtAv1EncApp"
        },
    )))
}

/// Resolve only the requested implementation. A bad explicit override or managed
/// installation is an error, never permission to run a different PATH encoder.
pub(crate) async fn find_video_encoder(encoder: VideoEncoder) -> Result<Option<PathBuf>, String> {
    if encoder.is_hardware() {
        return Ok(None);
    }
    let Some((variable, _, alias)) = fork_config(encoder) else {
        let names: &[&str] = match encoder {
            VideoEncoder::X264 => &["x264"],
            VideoEncoder::AomAv1 => &["aomenc"],
            VideoEncoder::X265Standalone => &["x265"],
            VideoEncoder::VpxStandalone => &["vpxenc"],
            encoder if encoder.is_ffmpeg() => &["ffmpeg"],
            _ => unreachable!("forks handled separately"),
        };
        return find_executable(names).await;
    };
    let legacy_override =
        encoder == VideoEncoder::SvtAv1 && env::var_os("JESSES_SVT_AV1").is_some();
    let search = tokio::task::spawn_blocking(move || {
        let variable = if encoder == VideoEncoder::SvtAv1
            && env::var_os(variable).is_none()
            && env::var_os("JESSES_SVT_AV1_HDR").is_some()
        {
            "JESSES_SVT_AV1_HDR"
        } else {
            variable
        };
        let override_path = env::var_os(variable)
            .or_else(|| {
                (encoder == VideoEncoder::SvtAv1)
                    .then(|| env::var_os("JESSES_SVT_AV1_HDR"))
                    .flatten()
            })
            .map(PathBuf::from);
        resolve_encoder_fork_location(
            encoder,
            override_path.as_deref(),
            || managed_encoder_path(encoder),
            || crate::bundled_tools::find(encoder_tool_id(encoder)),
            || {
                if encoder == VideoEncoder::SvtAv1 {
                    find_executable_blocking(&[
                        "SvtAv1EncApp-HDR".to_owned(),
                        alias.to_owned(),
                        "svtav1encapp".to_owned(),
                    ])
                } else {
                    find_executable_blocking(&[alias.to_owned()])
                }
            },
        )
        .map_err(|error| {
            if override_path.is_some() {
                format!("{variable}: {error}")
            } else {
                error
            }
        })
    });
    let found = match tokio::time::timeout(LOCATION_TIMEOUT, search).await {
        Ok(Ok(result)) => result,
        Ok(Err(error)) => Err(format!("Encoder discovery could not finish: {error}")),
        Err(_) => {
            Err("Encoder discovery timed out while checking its configured locations.".into())
        }
    }?;
    if encoder == VideoEncoder::SvtAv1
        && !legacy_override
        && let Some(path) = &found
    {
        validate_source_svt(path).await?;
    }
    Ok(found)
}

fn source_svt_marker() -> Result<&'static str, String> {
    static MARKER: std::sync::OnceLock<Result<String, String>> = std::sync::OnceLock::new();
    MARKER
        .get_or_init(|| {
            let manifest: serde_json::Value =
                serde_json::from_str(include_str!("../../../scripts/svt-forks.json"))
                    .map_err(|cause| cause.to_string())?;
            let provider = manifest["sourceProvider"]
                .as_str()
                .ok_or("The source SVT provider pin is missing.")?;
            let asset = if cfg!(windows) {
                "windowsX86_64"
            } else {
                "linuxX86_64"
            };
            manifest["encoders"]
                .as_array()
                .and_then(|values| values.iter().find(|value| value["id"] == provider))
                .and_then(|value| value["assets"][asset]["versionMarker"].as_str())
                .map(str::to_owned)
                .ok_or_else(|| "The source SVT version pin is missing.".into())
        })
        .as_ref()
        .map(String::as_str)
        .map_err(Clone::clone)
}

async fn validate_source_svt(path: &Path) -> Result<(), String> {
    let output = crate::process::run_tool(
        path,
        &[OsString::from("--version")],
        Duration::from_secs(5),
        64 * 1024,
    )
    .await
    .map_err(|cause| cause.to_string())?;
    if let Some(detail) = hdr_runtime_error(VideoEncoder::SvtAv1, output.status) {
        return Err(detail.into());
    }
    let identity = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if output.status.success() && source_svt_identity_matches(&identity)? {
        return Ok(());
    }
    Err(format!(
        "The source SVT choice requires the qualified {} provider; {} reports {}. Install that provider. An intentional legacy mainline override must use JESSES_SVT_AV1.",
        source_svt_marker()?,
        path.display(),
        identity.trim()
    ))
}

fn source_svt_identity_matches(identity: &str) -> Result<bool, String> {
    let marker = source_svt_marker()?;
    Ok(identity.lines().any(|line| {
        line.trim()
            .strip_prefix(marker)
            .is_some_and(|tail| tail.is_empty() || tail.starts_with(char::is_whitespace))
    }))
}

fn encoder_tool_id(encoder: VideoEncoder) -> &'static str {
    match encoder {
        VideoEncoder::SvtAv1 => "svt-av1-hdr",
        VideoEncoder::SvtAv1FiveFish => "svt-av1-5fish",
        VideoEncoder::SvtAv1Hdr => "svt-av1-hdr",
        VideoEncoder::X264 => "x264",
        VideoEncoder::X265
        | VideoEncoder::Vp9
        | VideoEncoder::H264Nvenc
        | VideoEncoder::HevcNvenc => "ffmpeg",
        VideoEncoder::AomAv1 => "aomenc",
        VideoEncoder::X265Standalone => "x265",
        VideoEncoder::VpxStandalone => "vpxenc",
    }
}

fn hdr_runtime_error(
    encoder: VideoEncoder,
    status: std::process::ExitStatus,
) -> Option<&'static str> {
    if cfg!(windows)
        && matches!(encoder, VideoEncoder::SvtAv1 | VideoEncoder::SvtAv1Hdr)
        && matches!(
            status.code().map(|code| code as u32),
            Some(0xC0000135 | 0xC0000139)
        )
    {
        return Some(
            "The HDR encoder could not load its runtime. Install Microsoft Visual C++ v14 Redistributable (x64) from https://aka.ms/vc14/vc_redist.x64.exe, then refresh Tools.",
        );
    }
    None
}

fn resolve_encoder_fork_location(
    encoder: VideoEncoder,
    explicit: Option<&Path>,
    managed: impl FnOnce() -> Result<Option<PathBuf>, String>,
    bundled: impl FnOnce() -> Result<Option<PathBuf>, String>,
    alias: impl FnOnce() -> Result<Option<PathBuf>, String>,
) -> Result<Option<PathBuf>, String> {
    if explicit.is_none() && cfg!(windows) && encoder_tool_id(encoder) == "svt-av1-hdr" {
        // The verified Windows package owns the default when present,
        // including any error. An explicit override remains authoritative.
        if let Some(path) = bundled()? {
            return Ok(Some(path));
        }
        return resolve_fork_location(None, managed, alias);
    }
    resolve_fork_location(explicit, managed, || match bundled()? {
        Some(path) => Ok(Some(path)),
        None => alias(),
    })
}

fn resolve_fork_location(
    explicit: Option<&Path>,
    managed: impl FnOnce() -> Result<Option<PathBuf>, String>,
    alias: impl FnOnce() -> Result<Option<PathBuf>, String>,
) -> Result<Option<PathBuf>, String> {
    if let Some(path) = explicit {
        return resolve_video_candidate(path).map(Some);
    }
    if let Some(path) = managed()? {
        match path.try_exists() {
            Ok(true) => return resolve_video_candidate(&path).map(Some),
            Ok(false) => {}
            Err(error) => {
                return Err(format!(
                    "Cannot inspect managed encoder {}: {error}",
                    path.display()
                ));
            }
        }
    }
    alias()
}

fn resolve_video_candidate(path: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute() || !executable_file(path) {
        return Err(format!(
            "The encoder must be an existing absolute executable file: {}",
            path.display()
        ));
    }
    #[cfg(windows)]
    if !path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
    {
        return Err("Encoder overrides must point to a native .exe file.".into());
    }
    resolve_executable(path)
}

/// Check the process response at both capability discovery and job startup.
/// A familiar filename alone cannot identify an SVT implementation.
pub(crate) fn validate_video_encoder_version(
    encoder: VideoEncoder,
    output: &str,
) -> Result<(), String> {
    let line = output
        .lines()
        .map(str::trim)
        .find(|line| {
            let lower = line.to_ascii_lowercase();
            match encoder {
                VideoEncoder::X264 => lower.starts_with("x264 "),
                VideoEncoder::X265Standalone => lower.starts_with("x265 "),
                VideoEncoder::AomAv1 => lower.contains("aomenc") || lower.contains("aom codec"),
                VideoEncoder::VpxStandalone => {
                    lower.contains("vpxenc") || lower.contains("vpx codec")
                }
                encoder if encoder.is_ffmpeg() => lower.starts_with("ffmpeg version "),
                _ => lower.starts_with("svt-av1"),
            }
        })
        .ok_or_else(|| {
            "The executable did not report the requested encoder identity.".to_owned()
        })?;
    let lower = line.to_ascii_lowercase();
    let five_fish = lower.contains("[5fish]") || lower.contains("svt-av1-5fish");
    let hdr = lower.starts_with("svt-av1-hdr ") || lower.contains("[hdr]");
    let known_fork = five_fish
        || hdr
        || ["psy", "essential"]
            .iter()
            .any(|marker| lower.contains(marker));
    let matches = match encoder {
        VideoEncoder::SvtAv1 => !known_fork || (hdr && !five_fish),
        VideoEncoder::SvtAv1FiveFish => five_fish && !hdr,
        // Patman's mod is no longer qualified: its tune numbering differs.
        VideoEncoder::SvtAv1Hdr => hdr && !five_fish && !lower.contains("[mod by patman]"),
        VideoEncoder::X264 => lower.starts_with("x264 "),
        VideoEncoder::X265Standalone => lower.starts_with("x265 "),
        VideoEncoder::AomAv1 => lower.contains("aomenc") || lower.contains("aom codec"),
        VideoEncoder::VpxStandalone => lower.contains("vpxenc") || lower.contains("vpx codec"),
        VideoEncoder::X265
        | VideoEncoder::Vp9
        | VideoEncoder::H264Nvenc
        | VideoEncoder::HevcNvenc => lower.starts_with("ffmpeg version "),
    };
    if matches {
        Ok(())
    } else {
        Err(format!(
            "Encoder identity mismatch: requested {}, but the executable reports {line}.",
            encoder.name()
        ))
    }
}

/// Only absolute PATH entries and native executable files are candidates. Empty
/// or relative PATH entries must never implicitly execute a file from the CWD.
/// Filesystem calls run outside async workers, with a caller-facing time limit.
/// A timeout cannot cancel an OS metadata call already running in the blocking
/// pool, but a disconnected PATH directory cannot hold up the UI response.
pub(crate) async fn find_executable(names: &[&str]) -> Result<Option<PathBuf>, String> {
    Ok(find_tool(names, bundled_tools::find_verified)
        .await?
        .map(|tool| match tool {
            ToolLocation::Bundled(path) | ToolLocation::External(path) => path,
        }))
}

pub(crate) async fn find_av1an_with_runtime() -> Result<Option<Av1anWithRuntime>, String> {
    match find_tool(&["av1an"], |_| bundled_tools::find_verified_av1an()).await? {
        Some(ToolLocation::Bundled(av1an)) => Ok(Some(av1an)),
        Some(ToolLocation::External(executable)) => {
            let frameserver = bundled_tools::verify_av1an_runtime(&executable).await;
            Ok(Some(Av1anWithRuntime {
                executable,
                frameserver,
            }))
        }
        None => Ok(None),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ToolLocation<T> {
    Bundled(T),
    External(PathBuf),
}

async fn find_tool<T, Bundle>(
    names: &[&str],
    bundle: impl FnOnce(&'static str) -> Bundle + Send,
) -> Result<Option<ToolLocation<T>>, String>
where
    Bundle: std::future::Future<Output = Result<Option<T>, String>> + Send,
{
    let spec = TOOLS
        .iter()
        .find(|spec| names.iter().any(|name| spec.executables.contains(name)));
    if let Some(spec) = spec {
        let variable = format!("JESSES_{}", spec.id.replace('-', "_").to_ascii_uppercase());
        if let Some(override_path) = env::var_os(&variable) {
            let search = tokio::task::spawn_blocking(move || {
                resolve_video_candidate(&PathBuf::from(override_path))
                    .map(Some)
                    .map_err(|error| format!("{variable}: {error}"))
            });
            return location_result(
                search,
                LOCATION_TIMEOUT,
                "Tool discovery timed out while inspecting its explicit override.",
            )
            .await
            .map(|found| found.map(ToolLocation::External));
        }
    }
    resolve_bundle_or_path(
        async {
            match spec {
                Some(spec) => bundle(spec.id).await,
                None => Ok(None),
            }
        },
        || {
            let names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
            tokio::task::spawn_blocking(move || find_executable_blocking(&names))
        },
        LOCATION_TIMEOUT,
    )
    .await
}

async fn resolve_bundle_or_path<T>(
    bundle: impl std::future::Future<Output = Result<Option<T>, String>>,
    find_path: impl FnOnce() -> tokio::task::JoinHandle<Result<Option<PathBuf>, String>>,
    location_timeout: Duration,
) -> Result<Option<ToolLocation<T>>, String> {
    match bundle.await? {
        Some(tool) => Ok(Some(ToolLocation::Bundled(tool))),
        None => location_result(find_path(), location_timeout, PATH_TIMEOUT_DETAIL)
            .await
            .map(|found| found.map(ToolLocation::External)),
    }
}

async fn location_result(
    search: tokio::task::JoinHandle<Result<Option<PathBuf>, String>>,
    timeout: Duration,
    timeout_detail: &str,
) -> Result<Option<PathBuf>, String> {
    match tokio::time::timeout(timeout, search).await {
        Ok(Ok(result)) => result,
        Ok(Err(error)) => Err(format!("Tool discovery could not finish: {error}")),
        Err(_) => Err(timeout_detail.into()),
    }
}

fn find_executable_blocking(names: &[String]) -> Result<Option<PathBuf>, String> {
    let search_path = env::var_os("PATH").unwrap_or_default();
    let mut directories = env::split_paths(&search_path)
        .filter(|directory| directory.is_absolute())
        .collect::<Vec<_>>();
    #[cfg(target_os = "macos")]
    for directory in [
        "/opt/homebrew/opt/ffmpeg-full/bin",
        "/usr/local/opt/ffmpeg-full/bin",
        "/opt/homebrew/bin",
        "/usr/local/bin",
    ] {
        let directory = PathBuf::from(directory);
        if !directories.contains(&directory) {
            directories.push(directory);
        }
    }
    for directory in directories.drain(..) {
        for name in names {
            #[cfg(windows)]
            let filename = format!("{name}.exe");
            #[cfg(not(windows))]
            let filename = name;
            let candidate = directory.join(filename);
            if executable_file(&candidate) {
                return resolve_executable(&candidate).map(Some);
            }
        }
    }
    Ok(None)
}

/// Scoop's small launcher executables create a second process. Resolving its
/// transparent path-only sidecar keeps timeout/cancellation ownership on the
/// actual tool. Other shim behavior must not be silently discarded or executed.
fn resolve_executable(candidate: &Path) -> Result<PathBuf, String> {
    let sidecar = candidate.with_extension("shim");
    let file = match std::fs::File::open(&sidecar) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return candidate.canonicalize().map_err(|error| {
                format!(
                    "The executable {} could not be resolved: {error}",
                    candidate.display()
                )
            });
        }
        Err(error) => {
            return Err(format!(
                "The executable shim {} could not be read: {error}",
                sidecar.display()
            ));
        }
    };
    let unsupported = || {
        format!(
            "Unsupported executable shim {}. Only a quoted, absolute path-only shim is supported; add the actual tool directory to PATH. Arguments, environment changes, and elevation are not supported.",
            sidecar.display(),
        )
    };
    let mut bytes = Vec::new();
    file.take(16 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            format!(
                "The executable shim {} could not be read: {error}",
                sidecar.display()
            )
        })?;
    if bytes.len() > 16 * 1024 {
        return Err(unsupported());
    }
    let contents = std::str::from_utf8(&bytes).map_err(|_| unsupported())?;
    let mut lines = contents
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let line = lines.next().ok_or_else(&unsupported)?;
    if lines.next().is_some() {
        return Err(unsupported());
    }
    let target = line
        .strip_prefix("path")
        .and_then(|value| value.trim_start().strip_prefix('='))
        .map(str::trim)
        .and_then(|value| value.strip_prefix('"'))
        .and_then(|value| value.strip_suffix('"'))
        .filter(|value| !value.is_empty() && !value.contains(['"', '\0']))
        .ok_or_else(&unsupported)?;
    let target = Path::new(target);
    if !target.is_absolute() || !executable_file(target) {
        return Err(unsupported());
    }
    #[cfg(windows)]
    if !target
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
    {
        return Err(unsupported());
    }
    let target = target.canonicalize().map_err(|_| unsupported())?;
    if target
        .with_extension("shim")
        .try_exists()
        .map_err(|_| unsupported())?
    {
        return Err(unsupported());
    }
    Ok(target)
}

pub(crate) fn executable_file(path: &std::path::Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_file()
    }
}

async fn discover(spec: ToolSpec) -> ToolInfo {
    let mut info = ToolInfo {
        id: spec.id.into(),
        name: spec.name.into(),
        available: false,
        path: None,
        version: None,
        detail: None,
    };
    let encoder = tool_encoder(spec.id);
    let found = if spec.id == "av1an" {
        find_av1an_with_runtime()
            .await
            .map(|found| found.map(|av1an| (av1an.executable, av1an.frameserver)))
    } else {
        let found = if let Some(encoder) = encoder {
            find_video_encoder(encoder).await
        } else {
            find_executable(spec.executables).await
        };
        found.map(|found| found.map(|path| (path, Ok(None))))
    };
    let (executable, frameserver) = match found {
        Ok(Some(found)) => found,
        Ok(None) => {
            info.detail = Some(
                if encoder.is_some_and(|encoder| fork_config(encoder).is_some()) {
                    "Not found in its configured override, managed install, package, or distinct PATH alias. Install this fork and refresh Tools.".into()
                } else {
                    "Not found in its configured override, package, or PATH. Install the tool and restart jesses.".into()
                },
            );
            return info;
        }
        Err(detail) => {
            info.detail = Some(detail);
            return info;
        }
    };
    info.path = Some(executable.to_string_lossy().into_owned());
    let environment = match frameserver {
        Ok(Some(directory)) => {
            let mut path = directory.as_os_str().to_owned();
            if let Some(inherited) = env::var_os("PATH") {
                path.push(if cfg!(windows) { ";" } else { ":" });
                path.push(inherited);
            }
            Some(bundled_tools::frameserver_environment(&directory, &path))
        }
        Ok(None) => None,
        Err(detail) => {
            info.detail = Some(detail);
            return info;
        }
    };
    match crate::process::run_tool_with_environment(
        &executable,
        &[OsString::from(spec.version_arg)],
        Duration::from_secs(if spec.id == "av1an" { 30 } else { 5 }),
        64 * 1024,
        environment.as_ref(),
    )
    .await
    {
        Ok(output) if output.status.success() => {
            if let Some(encoder) = encoder {
                let combined = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                if let Err(detail) = validate_video_encoder_version(encoder, &combined) {
                    info.detail = Some(detail);
                    return info;
                }
            }
            info.available = true;
            let combined = if output.stdout.is_empty() {
                &output.stderr
            } else {
                &output.stdout
            };
            info.version = String::from_utf8_lossy(combined)
                .lines()
                .find(|line| !line.trim().is_empty())
                .map(|line| line.trim().chars().take(200).collect());
        }
        Ok(output) => {
            info.detail = Some(
                encoder
                    .and_then(|encoder| hdr_runtime_error(encoder, output.status))
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("Version check failed ({}).", output.status)),
            );
        }
        Err(error) => {
            info.detail = Some(error.to_string());
        }
    }
    info
}

/// Checks all known tools concurrently; missing optional tools remain
/// explicit capability results and do not prevent media inspection.
pub async fn get_capabilities() -> Vec<ToolInfo> {
    let (ffmpeg, ffprobe, svt, av1an, x264, five_fish, hdr, aom, vpx, x265, mkvmerge, grav) = tokio::join!(
        discover(TOOLS[0]),
        discover(TOOLS[1]),
        discover(TOOLS[2]),
        discover(TOOLS[3]),
        discover(TOOLS[4]),
        discover(TOOLS[5]),
        discover(TOOLS[6]),
        discover(TOOLS[7]),
        discover(TOOLS[8]),
        discover(TOOLS[9]),
        discover(TOOLS[10]),
        discover(TOOLS[11]),
    );
    vec![
        ffmpeg, ffprobe, svt, av1an, x264, five_fish, hdr, aom, vpx, x265, mkvmerge, grav,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn slow_bundle_verification_does_not_consume_the_bounded_path_search_budget() {
        let bundled = PathBuf::from("verified-ffmpeg");
        let resolved = resolve_bundle_or_path(
            async {
                tokio::time::sleep(Duration::from_millis(20)).await;
                Ok(Some(bundled.clone()))
            },
            || panic!("a verified bundle must not search PATH"),
            Duration::ZERO,
        )
        .await;
        assert_eq!(resolved.unwrap(), Some(ToolLocation::Bundled(bundled)));

        let failure = resolve_bundle_or_path(
            async { Err::<Option<PathBuf>, _>("corrupt bundle".into()) },
            || panic!("a corrupt bundle must not search PATH"),
            Duration::ZERO,
        )
        .await;
        assert_eq!(failure.unwrap_err(), "corrupt bundle");

        let (release, blocked) = std::sync::mpsc::channel();
        let fallback = resolve_bundle_or_path(
            async { Ok(None::<PathBuf>) },
            || {
                tokio::task::spawn_blocking(move || {
                    // Hold a slow location lookup until its caller observes the deadline.
                    blocked.recv_timeout(Duration::from_secs(5)).unwrap();
                    Ok(None)
                })
            },
            Duration::ZERO,
        )
        .await;
        release.send(()).unwrap();
        assert_eq!(fallback.unwrap_err(), PATH_TIMEOUT_DETAIL);
    }

    #[test]
    fn fingerprints_distinguish_each_implementation_and_reject_other_known_forks() {
        let identities = [
            (VideoEncoder::SvtAv1, "SVT-AV1 Encoder Lib v4.1.0"),
            (
                VideoEncoder::SvtAv1FiveFish,
                "SVT-AV1 [5fish] v2.3.260827 (release)",
            ),
            (
                VideoEncoder::SvtAv1Hdr,
                "SVT-AV1-HDR v4.3.0-g6d661b6b5 (release)\nHDR Release: N/A",
            ),
            (VideoEncoder::X264, "x264 0.165.3222M b35605a"),
        ];
        for (requested, _) in identities {
            for (actual, version) in identities {
                assert_eq!(
                    validate_video_encoder_version(requested, version).is_ok(),
                    requested == actual
                        || (requested == VideoEncoder::SvtAv1 && actual == VideoEncoder::SvtAv1Hdr)
                );
            }
            assert!(validate_video_encoder_version(requested, "unrelated tool 1.0").is_err());
        }
        for fork in [
            "SVT-AV1-PSY v3.0",
            "SVT-AV1-PSYEX v3.0",
            "SVT-AV1-ESSENTIAL v4.0",
        ] {
            assert!(validate_video_encoder_version(VideoEncoder::SvtAv1, fork).is_err());
        }
    }

    #[test]
    fn source_svt_identity_requires_qualified_hdr_and_retains_explicit_legacy_mainline() {
        let qualified = "SVT-AV1-HDR v4.3.1-g421c65909 (release)\nHDR Release: N/A";
        let patman =
            "SVT-AV1-HDR v4.1.0+77+85-e4b6c4ff5 [Mod by Patman] (release)\nHDR Release: N/A";
        assert!(source_svt_identity_matches(qualified).unwrap());
        assert!(validate_video_encoder_version(VideoEncoder::SvtAv1Hdr, qualified).is_ok());
        assert!(!source_svt_identity_matches(patman).unwrap());
        assert!(validate_video_encoder_version(VideoEncoder::SvtAv1Hdr, patman).is_err());
        for identity in [
            "SVT-AV1 Encoder Lib v4.2.0",
            "SVT-AV1-HDR v4.2.0",
            "SVT-AV1-HDR v4.1.0-21-g00333404f (release)",
            "SVT-AV1 [5fish] v2.3.260827",
            &format!("{}bad", source_svt_marker().unwrap()),
        ] {
            assert!(!source_svt_identity_matches(identity).unwrap());
        }
        assert!(
            validate_video_encoder_version(VideoEncoder::SvtAv1, "SVT-AV1 Encoder Lib v4.2.0")
                .is_ok()
        );
        assert_eq!(encoder_tool_id(VideoEncoder::SvtAv1), "svt-av1-hdr");
    }

    #[test]
    fn fork_location_precedence_cannot_fall_back_after_a_bad_explicit_selection() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = env::temp_dir().join(format!(
            "jesses-fork-location-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir(&directory).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(directory.clone());
        let explicit = directory.join("explicit.exe");
        let managed = directory.join("managed.exe");
        for path in [&explicit, &managed] {
            std::fs::write(path, b"test fixture").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
        }
        let no_fallback = || -> Result<Option<PathBuf>, String> { panic!("unexpected fallback") };
        for encoder in [VideoEncoder::SvtAv1, VideoEncoder::SvtAv1Hdr] {
            assert_eq!(
                resolve_encoder_fork_location(
                    encoder,
                    Some(&explicit),
                    no_fallback,
                    no_fallback,
                    no_fallback
                )
                .unwrap(),
                Some(explicit.canonicalize().unwrap())
            );
            assert_eq!(
                resolve_encoder_fork_location(
                    encoder,
                    None,
                    || Ok(Some(managed.clone())),
                    || Ok(None),
                    no_fallback
                )
                .unwrap(),
                Some(managed.canonicalize().unwrap())
            );
        }
        assert_eq!(
            resolve_fork_location(Some(&explicit), no_fallback, no_fallback).unwrap(),
            Some(explicit.canonicalize().unwrap())
        );
        assert!(
            resolve_fork_location(
                Some(&directory.join("missing.exe")),
                no_fallback,
                no_fallback
            )
            .is_err()
        );
        assert!(
            resolve_fork_location(Some(Path::new("relative.exe")), no_fallback, no_fallback)
                .is_err()
        );
        assert_eq!(
            resolve_fork_location(None, || Ok(Some(managed.clone())), no_fallback).unwrap(),
            Some(managed.canonicalize().unwrap())
        );
        assert!(resolve_fork_location(None, || Ok(Some(directory.clone())), no_fallback).is_err());
        assert_eq!(
            resolve_fork_location(
                None,
                || Ok(Some(directory.join("missing.exe"))),
                || Ok(Some(explicit.clone()))
            )
            .unwrap(),
            Some(explicit)
        );
    }

    #[cfg(windows)]
    #[test]
    fn hdr_loader_failure_identifies_the_msvc_runtime() {
        use std::os::windows::process::ExitStatusExt;
        for code in [0xC0000135, 0xC0000139] {
            let status = std::process::ExitStatus::from_raw(code);
            let detail = hdr_runtime_error(VideoEncoder::SvtAv1Hdr, status).unwrap();
            assert!(detail.contains("Visual C++ v14 Redistributable (x64)"));
            assert!(detail.contains("https://aka.ms/vc14/vc_redist.x64.exe"));
            assert!(hdr_runtime_error(VideoEncoder::SvtAv1FiveFish, status).is_none());
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_hdr_bundle_precedes_managed_install_and_propagates_corruption() {
        let managed = || -> Result<Option<PathBuf>, String> { panic!("unexpected managed lookup") };
        let bundled_path = PathBuf::from("bundled/SvtAv1EncApp.exe");
        for encoder in [VideoEncoder::SvtAv1, VideoEncoder::SvtAv1Hdr] {
            assert_eq!(
                resolve_encoder_fork_location(
                    encoder,
                    None,
                    managed,
                    || Ok(Some(bundled_path.clone())),
                    || panic!("unexpected PATH search")
                )
                .unwrap(),
                Some(bundled_path.clone())
            );
            let error = resolve_encoder_fork_location(
                encoder,
                None,
                managed,
                || Err("bundled checksum mismatch".into()),
                || panic!("unexpected PATH search"),
            )
            .unwrap_err();
            assert_eq!(error, "bundled checksum mismatch");
        }
    }

    #[test]
    fn resolves_path_only_shims_and_rejects_behavior_changing_shims() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory =
            env::temp_dir().join(format!("jesses-shim-test-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(directory.clone());
        let shim = directory.join("ffprobe.exe");
        let actual = directory.join("actual-ffprobe.exe");
        std::fs::write(&shim, b"test placeholder").unwrap();
        std::fs::write(&actual, b"test placeholder").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&actual, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let contents = format!("path = \"{}\"\r\n", actual.display());
        std::fs::write(shim.with_extension("shim"), &contents).unwrap();
        assert_eq!(
            resolve_executable(&shim).unwrap(),
            actual.canonicalize().unwrap()
        );

        for extra in ["args = --unsafe", "env = VALUE=changed", "elevate = true"] {
            std::fs::write(
                shim.with_extension("shim"),
                format!("{contents}{extra}\r\n"),
            )
            .unwrap();
            let error = resolve_executable(&shim).unwrap_err();
            assert!(error.contains("path-only shim"), "{error}");
            assert!(error.contains("ffprobe.shim"), "{error}");
        }
        std::fs::write(shim.with_extension("shim"), "path = \"relative-tool.exe\"").unwrap();
        assert!(resolve_executable(&shim).is_err());
    }
}
