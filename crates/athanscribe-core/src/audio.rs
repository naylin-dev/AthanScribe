//! Audio probing, normalization and long-recording chunking.
//!
//! Probing and transcoding shell out to `ffprobe`/`ffmpeg` asynchronously.
//! Splitting the normalized 16 kHz mono PCM WAV into chunk files is done in
//! Rust, so it needs no extra processes and keeps exact chunk offsets.

use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Deserializer, Serialize};
use tokio::process::Command;
use tokio::sync::watch;

use crate::error::{CoreError, Result};

/// Audio format produced by normalization: 16 kHz, mono, 16-bit PCM.
pub const NORMALIZED_SAMPLE_RATE: u32 = 16_000;
pub const NORMALIZED_CHANNELS: u16 = 1;
pub const NORMALIZED_BITS_PER_SAMPLE: u16 = 16;

/// Cooperative cancellation flag shared with async audio operations.
#[derive(Debug, Clone)]
pub struct CancelToken {
    tx: Arc<watch::Sender<bool>>,
}

impl Default for CancelToken {
    fn default() -> Self {
        Self::new()
    }
}

impl CancelToken {
    /// Create a token that is not cancelled yet.
    pub fn new() -> Self {
        let (tx, _rx) = watch::channel(false);
        Self {
            tx: Arc::new(tx),
        }
    }

    /// Request cancellation; any running ffmpeg child is killed.
    pub fn cancel(&self) {
        self.tx.send_replace(true);
    }

    /// Whether cancellation was requested.
    pub fn is_cancelled(&self) -> bool {
        *self.tx.borrow()
    }

    /// Resolves as soon as cancellation is requested.
    pub async fn cancelled(&self) {
        let mut rx = self.tx.subscribe();
        if *rx.borrow() {
            return;
        }
        let _ = rx.wait_for(|cancelled| *cancelled).await;
    }
}

fn check_cancelled(cancel: Option<&CancelToken>) -> Result<()> {
    match cancel {
        Some(token) if token.is_cancelled() => Err(CoreError::Cancelled),
        _ => Ok(()),
    }
}

/// Basic metadata reported by `ffprobe`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioProbe {
    pub duration_ms: i64,
    pub sample_rate: u32,
    pub channels: u32,
    pub format_name: String,
    pub codec_name: Option<String>,
    pub size_bytes: Option<u64>,
}

/// Chunk length and overlap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkConfig {
    pub chunk_ms: i64,
    pub overlap_ms: i64,
}

impl Default for ChunkConfig {
    fn default() -> Self {
        Self {
            chunk_ms: 60_000,
            overlap_ms: 2_000,
        }
    }
}

impl ChunkConfig {
    /// Validate that chunk length is positive and overlap is smaller than it.
    pub fn validate(&self) -> Result<()> {
        if self.chunk_ms <= 0 {
            return Err(CoreError::InvalidConfig(format!(
                "chunk_ms must be positive, got {}",
                self.chunk_ms
            )));
        }
        if self.overlap_ms < 0 {
            return Err(CoreError::InvalidConfig(format!(
                "overlap_ms must not be negative, got {}",
                self.overlap_ms
            )));
        }
        if self.overlap_ms >= self.chunk_ms {
            return Err(CoreError::InvalidConfig(format!(
                "overlap_ms ({}) must be smaller than chunk_ms ({})",
                self.overlap_ms, self.chunk_ms
            )));
        }
        Ok(())
    }
}

/// Offset window of one chunk within its source audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkWindow {
    pub chunk_index: u32,
    pub start_ms: i64,
    pub end_ms: i64,
}

impl ChunkWindow {
    /// Length of the window in milliseconds.
    pub fn duration_ms(&self) -> i64 {
        self.end_ms - self.start_ms
    }
}

/// A rendered chunk file plus the offsets it was cut from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreparedChunk {
    pub chunk_index: u32,
    pub start_ms: i64,
    pub end_ms: i64,
    pub path: PathBuf,
}

/// Result of [`preprocess_audio`]: probe data, normalized WAV and chunk files.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreparedAudio {
    pub probe: AudioProbe,
    pub normalized_wav: PathBuf,
    pub chunks: Vec<PreparedChunk>,
}

/// Compute overlapping chunk windows covering `total_ms` of audio.
///
/// The first window starts at 0; every following window advances by
/// `chunk_ms - overlap_ms`; the last window is clamped to `total_ms`.
pub fn chunk_windows(total_ms: i64, config: &ChunkConfig) -> Result<Vec<ChunkWindow>> {
    config.validate()?;
    if total_ms < 0 {
        return Err(CoreError::InvalidConfig(format!(
            "total_ms must not be negative, got {total_ms}"
        )));
    }
    if total_ms == 0 {
        return Ok(Vec::new());
    }

    let step = config.chunk_ms - config.overlap_ms;
    let mut windows = Vec::new();
    let mut start_ms = 0i64;
    let mut chunk_index: u32 = 0;

    loop {
        let end_ms = start_ms.saturating_add(config.chunk_ms).min(total_ms);
        windows.push(ChunkWindow {
            chunk_index,
            start_ms,
            end_ms,
        });
        if end_ms >= total_ms {
            break;
        }
        start_ms += step;
        chunk_index = chunk_index.checked_add(1).ok_or_else(|| {
            CoreError::InvalidConfig("chunk configuration produces too many chunks".to_string())
        })?;
    }

    Ok(windows)
}

/// A temporary working directory that is removed when dropped.
#[derive(Debug)]
pub struct TempWorkDir {
    path: PathBuf,
}

impl TempWorkDir {
    /// Create a unique temporary directory under the OS temp directory.
    pub fn new(prefix: &str) -> Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "{prefix}-{}-{nanos}-{counter}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path)?;
        Ok(Self { path })
    }

    /// Path of the temporary directory.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempWorkDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

// ----------------------------------------------------------------------
// ffprobe / ffmpeg
// ----------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct FfprobeOutput {
    #[serde(default)]
    format: Option<FfprobeFormat>,
    #[serde(default)]
    streams: Vec<FfprobeStream>,
}

#[derive(Debug, Deserialize)]
struct FfprobeFormat {
    #[serde(default)]
    format_name: Option<String>,
    #[serde(default, deserialize_with = "de_opt_f64")]
    duration: Option<f64>,
    #[serde(default)]
    size: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FfprobeStream {
    #[serde(default)]
    codec_type: Option<String>,
    #[serde(default)]
    codec_name: Option<String>,
    #[serde(default)]
    sample_rate: Option<String>,
    #[serde(default)]
    channels: Option<u32>,
    #[serde(default, deserialize_with = "de_opt_f64")]
    duration: Option<f64>,
}

fn de_opt_f64<'de, D>(deserializer: D) -> std::result::Result<Option<f64>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum NumOrStr {
        Num(f64),
        Str(String),
    }

    let value = Option::<NumOrStr>::deserialize(deserializer)?;
    Ok(match value {
        None => None,
        Some(NumOrStr::Num(n)) => Some(n),
        Some(NumOrStr::Str(s)) => s.trim().parse::<f64>().ok(),
    })
}

async fn run_tool(
    tool: &str,
    args: &[OsString],
    cancel: Option<&CancelToken>,
) -> Result<Vec<u8>> {
    check_cancelled(cancel)?;

    // Resolve the executable through PATH plus well-known install directories
    // so GUI launches on macOS (which lack shell PATH entries such as
    // Homebrew's bin dirs) can still run installed tools.
    let program = find_tool_in(tool, &tool_search_dirs()).unwrap_or_else(|| PathBuf::from(tool));
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let child = command.spawn().map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => CoreError::ToolMissing(tool.to_string()),
        _ => CoreError::Io(err),
    })?;

    let output = match cancel {
        Some(token) => {
            tokio::select! {
                result = child.wait_with_output() => result?,
                _ = token.cancelled() => return Err(CoreError::Cancelled),
            }
        }
        None => child.wait_with_output().await?,
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(CoreError::CommandFailed {
            tool: tool.to_string(),
            code: output.status.code(),
            stderr,
        });
    }

    Ok(output.stdout)
}

/// External tools every transcription job needs on `PATH`.
pub const REQUIRED_TOOLS: [&str; 2] = ["ffprobe", "ffmpeg"];

/// Result of the startup preflight check for the external audio tools.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolPreflight {
    /// Required tools that were not found on `PATH` (empty when all present).
    pub missing: Vec<String>,
    /// Actionable message naming each missing tool, built from
    /// [`CoreError::ToolMissing`]; `None` when every tool is present.
    pub message: Option<String>,
    /// Platform-specific install guidance for the current OS.
    pub guidance: String,
}

impl ToolPreflight {
    /// Whether every required tool was found.
    pub fn is_ready(&self) -> bool {
        self.missing.is_empty()
    }
}

/// Platform-specific install guidance for `ffmpeg`/`ffprobe`.
pub fn install_guidance(os: &str) -> String {
    match os {
        "macos" => concat!(
            "Install both tools with Homebrew: brew install ffmpeg ",
            "(ffmpeg and ffprobe ship together). AthanScribe also looks in ",
            "/opt/homebrew/bin and /usr/local/bin, so no PATH changes are needed; ",
            "just restart AthanScribe."
        )
        .to_string(),
        "linux" => concat!(
            "Install both tools with your package manager, for example ",
            "`sudo apt install ffmpeg` (Debian/Ubuntu), `sudo dnf install ffmpeg` ",
            "(Fedora) or `sudo pacman -S ffmpeg` (Arch), then restart AthanScribe."
        )
        .to_string(),
        "windows" => concat!(
            "Download a build from https://ffmpeg.org/download.html, extract it, ",
            "and add the folder containing ffmpeg.exe and ffprobe.exe to PATH, ",
            "then restart AthanScribe."
        )
        .to_string(),
        _ => concat!(
            "Install ffmpeg and ffprobe with your platform's package manager ",
            "(or from https://ffmpeg.org/download.html), then restart AthanScribe."
        )
        .to_string(),
    }
}

/// Directories that desktop launches on macOS do not inherit in `PATH` but
/// where Homebrew installs `ffmpeg`/`ffprobe`.
fn extra_tool_dirs() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        vec![
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ]
    }
    #[cfg(not(target_os = "macos"))]
    {
        Vec::new()
    }
}

/// Directories searched for the external audio tools: `PATH` entries first,
/// then [`extra_tool_dirs`].
pub fn tool_search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    for dir in extra_tool_dirs() {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

/// Whether `path` is an executable file.
pub(crate) fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Look for `tool` in `dirs` without executing anything.
pub(crate) fn find_tool_in(tool: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    let mut names = vec![tool.to_string()];
    if cfg!(windows) {
        names.insert(0, format!("{tool}.exe"));
    }
    for dir in dirs {
        for name in &names {
            let candidate = dir.join(name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// Preflight check for [`REQUIRED_TOOLS`] against an explicit search path and
/// OS name. Never executes the tools; the runtime check reads `PATH`.
pub fn preflight_tools_in(search_dirs: &[PathBuf], os: &str) -> ToolPreflight {
    let mut missing = Vec::new();
    let mut messages = Vec::new();
    for tool in REQUIRED_TOOLS {
        if find_tool_in(tool, search_dirs).is_none() {
            missing.push(tool.to_string());
            messages.push(CoreError::ToolMissing(tool.to_string()).to_string());
        }
    }
    let message = if missing.is_empty() {
        None
    } else {
        Some(messages.join("; "))
    };
    ToolPreflight {
        missing,
        message,
        guidance: install_guidance(os),
    }
}

/// Preflight check for the external tools jobs need (`ffprobe`, `ffmpeg`).
///
/// Reports the exact missing executable and platform-specific install
/// guidance without blocking any part of the app or running the binaries.
pub fn preflight_tools() -> ToolPreflight {
    preflight_tools_in(&tool_search_dirs(), std::env::consts::OS)
}

/// Probe duration and basic metadata of `input` using `ffprobe`.
///
/// Returns [`CoreError::ToolMissing`] when `ffprobe` is not on `PATH`.
pub async fn probe_audio(input: &Path, cancel: Option<&CancelToken>) -> Result<AudioProbe> {
    let args: Vec<OsString> = vec![
        "-v".into(),
        "error".into(),
        "-print_format".into(),
        "json".into(),
        "-show_format".into(),
        "-show_streams".into(),
        input.as_os_str().to_os_string(),
    ];
    let stdout = run_tool("ffprobe", &args, cancel).await?;
    parse_probe_json(&stdout)
}

fn parse_probe_json(stdout: &[u8]) -> Result<AudioProbe> {
    let parsed: FfprobeOutput = serde_json::from_slice(stdout).map_err(|err| {
        CoreError::Probe(format!("could not parse ffprobe output: {err}"))
    })?;

    let stream = parsed
        .streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("audio"))
        .ok_or_else(|| CoreError::Probe("no audio stream found".to_string()))?;

    let duration_secs = parsed
        .format
        .as_ref()
        .and_then(|f| f.duration)
        .or(stream.duration)
        .filter(|d| d.is_finite() && *d > 0.0)
        .ok_or_else(|| CoreError::Probe("audio duration is unknown".to_string()))?;
    let duration_ms = (duration_secs * 1000.0).round() as i64;
    if duration_ms <= 0 {
        return Err(CoreError::Probe("audio duration is zero".to_string()));
    }

    let sample_rate = stream
        .sample_rate
        .as_deref()
        .and_then(|s| s.parse::<u32>().ok())
        .ok_or_else(|| CoreError::Probe("audio sample rate is unknown".to_string()))?;
    let channels = stream
        .channels
        .filter(|c| *c > 0)
        .ok_or_else(|| CoreError::Probe("audio channel count is unknown".to_string()))?;

    let format_name = parsed
        .format
        .as_ref()
        .and_then(|f| f.format_name.clone())
        .unwrap_or_default();
    let size_bytes = parsed
        .format
        .as_ref()
        .and_then(|f| f.size.as_deref())
        .and_then(|s| s.parse::<u64>().ok());

    Ok(AudioProbe {
        duration_ms,
        sample_rate,
        channels,
        format_name,
        codec_name: stream.codec_name.clone(),
        size_bytes,
    })
}

/// Transcode `input` to a 16 kHz, mono, 16-bit PCM WAV at `output` using `ffmpeg`.
pub async fn transcode_to_normalized_wav(
    input: &Path,
    output: &Path,
    cancel: Option<&CancelToken>,
) -> Result<()> {
    let args: Vec<OsString> = vec![
        "-y".into(),
        "-v".into(),
        "error".into(),
        "-i".into(),
        input.as_os_str().to_os_string(),
        "-vn".into(),
        "-ac".into(),
        NORMALIZED_CHANNELS.to_string().into(),
        "-ar".into(),
        NORMALIZED_SAMPLE_RATE.to_string().into(),
        "-c:a".into(),
        "pcm_s16le".into(),
        "-f".into(),
        "wav".into(),
        output.as_os_str().to_os_string(),
    ];
    run_tool("ffmpeg", &args, cancel).await?;
    Ok(())
}

// ----------------------------------------------------------------------
// WAV inspection and splitting
// ----------------------------------------------------------------------

struct WavInfo {
    audio_format: u16,
    channels: u16,
    sample_rate: u32,
    bits_per_sample: u16,
    data_offset: u64,
    data_len: u64,
}

fn read_wav_info(file: &mut File) -> Result<WavInfo> {
    let file_len = file.metadata()?.len();
    if file_len < 12 {
        return Err(CoreError::InvalidAudio("file is too small to be a WAV".to_string()));
    }

    let mut riff = [0u8; 12];
    file.seek(SeekFrom::Start(0))?;
    file.read_exact(&mut riff)?;
    if &riff[0..4] != b"RIFF" || &riff[8..12] != b"WAVE" {
        return Err(CoreError::InvalidAudio(
            "not a RIFF/WAVE file".to_string(),
        ));
    }

    let mut audio_format = None;
    let mut channels = None;
    let mut sample_rate = None;
    let mut bits_per_sample = None;
    let mut data = None;

    let mut pos: u64 = 12;
    while pos + 8 <= file_len {
        file.seek(SeekFrom::Start(pos))?;
        let mut header = [0u8; 8];
        file.read_exact(&mut header)?;
        let id = &header[0..4];
        let size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as u64;
        let body_start = pos + 8;

        match id {
            b"fmt " => {
                if size < 16 || body_start + 16 > file_len {
                    return Err(CoreError::InvalidAudio(
                        "truncated fmt chunk".to_string(),
                    ));
                }
                let mut fmt = [0u8; 16];
                file.seek(SeekFrom::Start(body_start))?;
                file.read_exact(&mut fmt)?;
                audio_format = Some(u16::from_le_bytes([fmt[0], fmt[1]]));
                channels = Some(u16::from_le_bytes([fmt[2], fmt[3]]));
                sample_rate = Some(u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]));
                bits_per_sample = Some(u16::from_le_bytes([fmt[14], fmt[15]]));
            }
            b"data" => {
                let available = file_len.saturating_sub(body_start);
                let len = if size == 0 || size == u64::from(u32::MAX) {
                    available
                } else {
                    size.min(available)
                };
                data = Some((body_start, len));
                break;
            }
            _ => {}
        }

        pos = body_start + size + (size & 1);
    }

    let audio_format = audio_format
        .ok_or_else(|| CoreError::InvalidAudio("missing fmt chunk".to_string()))?;
    let channels =
        channels.ok_or_else(|| CoreError::InvalidAudio("missing fmt chunk".to_string()))?;
    let sample_rate =
        sample_rate.ok_or_else(|| CoreError::InvalidAudio("missing fmt chunk".to_string()))?;
    let bits_per_sample = bits_per_sample
        .ok_or_else(|| CoreError::InvalidAudio("missing fmt chunk".to_string()))?;
    let (data_offset, data_len) =
        data.ok_or_else(|| CoreError::InvalidAudio("missing data chunk".to_string()))?;

    if audio_format != 1 {
        return Err(CoreError::InvalidAudio(format!(
            "expected PCM WAV (format 1), got format {audio_format}"
        )));
    }
    if channels != NORMALIZED_CHANNELS
        || sample_rate != NORMALIZED_SAMPLE_RATE
        || bits_per_sample != NORMALIZED_BITS_PER_SAMPLE
    {
        return Err(CoreError::InvalidAudio(format!(
            "expected {NORMALIZED_SAMPLE_RATE} Hz mono {NORMALIZED_BITS_PER_SAMPLE}-bit PCM, \
             got {sample_rate} Hz, {channels} channel(s), {bits_per_sample}-bit"
        )));
    }

    Ok(WavInfo {
        audio_format,
        channels,
        sample_rate,
        bits_per_sample,
        data_offset,
        data_len,
    })
}

/// Read a normalized 16 kHz mono 16-bit PCM WAV into mono `f32` samples in
/// `-1.0..=1.0`, as expected by native ONNX speech models.
pub fn read_normalized_wav_samples(path: &Path) -> Result<Vec<f32>> {
    let mut file = File::open(path)?;
    let info = read_wav_info(&mut file)?;
    let byte_len = info.data_len.saturating_sub(info.data_len % 2) as usize;
    let mut bytes = vec![0u8; byte_len];
    file.seek(SeekFrom::Start(info.data_offset))?;
    file.read_exact(&mut bytes)?;
    Ok(bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|chunk| i16::from_le_bytes(*chunk) as f32 / 32_768.0)
        .collect())
}

fn build_wav_header(info: &WavInfo, data_len: u32) -> Result<[u8; 44]> {
    let riff_size = data_len
        .checked_add(36)
        .ok_or_else(|| CoreError::InvalidAudio("chunk is too large for a WAV file".to_string()))?;
    let byte_rate = info.sample_rate * u32::from(info.channels) * (u32::from(info.bits_per_sample) / 8);
    let block_align = info.channels * (info.bits_per_sample / 8);

    let mut header = [0u8; 44];
    header[0..4].copy_from_slice(b"RIFF");
    header[4..8].copy_from_slice(&riff_size.to_le_bytes());
    header[8..12].copy_from_slice(b"WAVE");
    header[12..16].copy_from_slice(b"fmt ");
    header[16..20].copy_from_slice(&16u32.to_le_bytes());
    header[20..22].copy_from_slice(&info.audio_format.to_le_bytes());
    header[22..24].copy_from_slice(&info.channels.to_le_bytes());
    header[24..28].copy_from_slice(&info.sample_rate.to_le_bytes());
    header[28..32].copy_from_slice(&byte_rate.to_le_bytes());
    header[32..34].copy_from_slice(&block_align.to_le_bytes());
    header[34..36].copy_from_slice(&info.bits_per_sample.to_le_bytes());
    header[36..40].copy_from_slice(b"data");
    header[40..44].copy_from_slice(&data_len.to_le_bytes());
    Ok(header)
}

/// Split a normalized 16 kHz mono PCM WAV into one WAV file per window.
///
/// Chunk files are written to `out_dir` as `chunk_0000.wav`, `chunk_0001.wav`, …
/// The exact sample ranges are copied from the source WAV, so returned
/// `start_ms`/`end_ms` offsets match the contained audio.
pub fn split_wav_into_chunks(
    wav_path: &Path,
    windows: &[ChunkWindow],
    out_dir: &Path,
) -> Result<Vec<PreparedChunk>> {
    std::fs::create_dir_all(out_dir)?;

    let mut source = File::open(wav_path)?;
    let info = read_wav_info(&mut source)?;

    let bytes_per_frame = u64::from(info.channels) * (u64::from(info.bits_per_sample) / 8);
    let bytes_per_second = u64::from(info.sample_rate) * bytes_per_frame;
    if bytes_per_second % 1000 != 0 {
        return Err(CoreError::InvalidAudio(
            "audio format does not map to whole milliseconds".to_string(),
        ));
    }
    let bytes_per_ms = bytes_per_second / 1000;

    let mut prepared = Vec::with_capacity(windows.len());
    let mut buffer = vec![0u8; 64 * 1024];

    for window in windows {
        if window.start_ms < 0 || window.end_ms <= window.start_ms {
            return Err(CoreError::InvalidConfig(format!(
                "chunk {} has invalid window {}..{}",
                window.chunk_index, window.start_ms, window.end_ms
            )));
        }

        let start_byte = (window.start_ms as u64).saturating_mul(bytes_per_ms);
        let mut len = ((window.end_ms as u64).saturating_mul(bytes_per_ms)).min(info.data_len);
        if start_byte >= info.data_len || len <= start_byte {
            return Err(CoreError::InvalidAudio(format!(
                "chunk {} window {}..{} lies outside the audio data",
                window.chunk_index, window.start_ms, window.end_ms
            )));
        }
        len -= start_byte;
        len -= len % bytes_per_frame;

        let data_len = u32::try_from(len).map_err(|_| {
            CoreError::InvalidAudio("chunk is too large for a WAV file".to_string())
        })?;
        let header = build_wav_header(&info, data_len)?;

        let path = out_dir.join(format!("chunk_{:04}.wav", window.chunk_index));
        let mut out = File::create(&path)?;
        out.write_all(&header)?;

        source.seek(SeekFrom::Start(info.data_offset + start_byte))?;
        let mut remaining = len;
        while remaining > 0 {
            let to_read = remaining.min(buffer.len() as u64) as usize;
            source.read_exact(&mut buffer[..to_read])?;
            out.write_all(&buffer[..to_read])?;
            remaining -= to_read as u64;
        }
        out.flush()?;

        prepared.push(PreparedChunk {
            chunk_index: window.chunk_index,
            start_ms: window.start_ms,
            end_ms: window.end_ms,
            path,
        });
    }

    Ok(prepared)
}

/// Probe, normalize and chunk `input` inside `work_dir`.
///
/// The normalized WAV lands at `<work_dir>/normalized.wav` and chunk files
/// under `<work_dir>/chunks/`. Cancellation is honoured before and between
/// steps and kills any running ffmpeg process.
pub async fn preprocess_audio(
    input: &Path,
    work_dir: &Path,
    config: &ChunkConfig,
    cancel: Option<&CancelToken>,
) -> Result<PreparedAudio> {
    config.validate()?;
    check_cancelled(cancel)?;

    let probe = probe_audio(input, cancel).await?;
    let windows = chunk_windows(probe.duration_ms, config)?;

    tokio::fs::create_dir_all(work_dir).await?;
    let normalized_wav = work_dir.join("normalized.wav");
    transcode_to_normalized_wav(input, &normalized_wav, cancel).await?;
    check_cancelled(cancel)?;

    let chunks_dir = work_dir.join("chunks");
    let wav_for_split = normalized_wav.clone();
    let windows_for_split = windows.clone();
    let chunks = tokio::task::spawn_blocking(move || {
        split_wav_into_chunks(&wav_for_split, &windows_for_split, &chunks_dir)
    })
    .await
    .map_err(|err| CoreError::Io(std::io::Error::other(err.to_string())))??;

    Ok(PreparedAudio {
        probe,
        normalized_wav,
        chunks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BYTES_PER_MS: u64 = 32; // 16000 Hz * 2 bytes / 1000

    /// Write a canonical normalized WAV whose samples encode their own
    /// millisecond offset (as a 16-bit little-endian sample index).
    fn write_test_wav(path: &Path, duration_ms: u64) {
        let samples = (duration_ms * 16) as u32;
        let data_len = samples * 2;
        let header = build_wav_header(
            &WavInfo {
                audio_format: 1,
                channels: 1,
                sample_rate: 16_000,
                bits_per_sample: 16,
                data_offset: 44,
                data_len: u64::from(data_len),
            },
            data_len,
        )
        .expect("header");
        let mut file = File::create(path).expect("create wav");
        file.write_all(&header).expect("header write");
        for sample in 0..samples {
            let value = (sample % 30_000) as u16;
            file.write_all(&value.to_le_bytes()).expect("sample write");
        }
        file.flush().expect("flush");
    }

    fn read_wav_data(path: &Path) -> Vec<u8> {
        let bytes = std::fs::read(path).expect("read");
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        bytes[44..].to_vec()
    }

    fn has_tool(name: &str) -> bool {
        std::process::Command::new(name)
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok()
    }

    #[test]
    fn default_config_is_60s_chunks_with_2s_overlap() {
        let config = ChunkConfig::default();
        assert_eq!(config.chunk_ms, 60_000);
        assert_eq!(config.overlap_ms, 2_000);
        assert!(config.validate().is_ok());
    }

    #[test]
    fn chunk_windows_cover_90_minute_recording_without_gaps() {
        let total_ms: i64 = 90 * 60 * 1000; // 5_400_000 ms
        let config = ChunkConfig::default();
        let windows = chunk_windows(total_ms, &config).expect("windows");

        // 60s chunks stepping 58s: 0, 58s, 116s, ... last window clamped at 90min.
        assert_eq!(windows.len(), 94);
        assert_eq!(windows[0].start_ms, 0);
        assert_eq!(windows[0].end_ms, 60_000);
        assert_eq!(windows[1].start_ms, 58_000);
        assert_eq!(windows[1].end_ms, 118_000);
        assert_eq!(windows.last().expect("last").end_ms, total_ms);
        assert_eq!(windows.last().expect("last").start_ms, 93 * 58_000);

        let step = config.chunk_ms - config.overlap_ms;
        for (i, window) in windows.iter().enumerate() {
            assert_eq!(window.chunk_index as usize, i);
            assert!(window.start_ms >= 0);
            assert!(window.end_ms <= total_ms);
            assert!(window.end_ms > window.start_ms);
            if i + 1 < windows.len() {
                let next = windows[i + 1];
                assert_eq!(next.start_ms, window.start_ms + step);
                // Consecutive chunks overlap by exactly the configured 2s.
                assert_eq!(window.end_ms - next.start_ms, config.overlap_ms);
                assert!(next.end_ms <= total_ms);
            }
        }
    }

    #[test]
    fn chunk_windows_handle_short_and_long_recordings() {
        let config = ChunkConfig::default();

        // 30 second recording fits in one chunk.
        let short = chunk_windows(30_000, &config).expect("short");
        assert_eq!(short.len(), 1);
        assert_eq!(short[0].start_ms, 0);
        assert_eq!(short[0].end_ms, 30_000);

        // 120 minute recording: 0, 58s, ... last step reaches 120min.
        let total_ms: i64 = 120 * 60 * 1000;
        let long = chunk_windows(total_ms, &config).expect("long");
        assert_eq!(long.last().expect("last").end_ms, total_ms);
        assert!(long.windows(2).all(|w| w[1].start_ms <= w[0].end_ms));

        // Zero length yields no chunks; negative is rejected.
        assert!(chunk_windows(0, &config).expect("zero").is_empty());
        assert!(chunk_windows(-1, &config).is_err());
    }

    #[test]
    fn chunk_config_is_validated() {
        let bad_chunk = ChunkConfig {
            chunk_ms: 0,
            overlap_ms: 0,
        };
        assert!(chunk_windows(1_000, &bad_chunk).is_err());

        let negative_overlap = ChunkConfig {
            chunk_ms: 1_000,
            overlap_ms: -10,
        };
        assert!(chunk_windows(1_000, &negative_overlap).is_err());

        let overlap_too_large = ChunkConfig {
            chunk_ms: 1_000,
            overlap_ms: 1_000,
        };
        assert!(chunk_windows(1_000, &overlap_too_large).is_err());
    }

    #[test]
    fn split_wav_produces_exact_offsets_and_samples() {
        let work = TempWorkDir::new("athanscribe-split").expect("temp dir");
        let wav = work.path().join("normalized.wav");
        write_test_wav(&wav, 3_000);

        let config = ChunkConfig {
            chunk_ms: 1_500,
            overlap_ms: 500,
        };
        let windows = chunk_windows(3_000, &config).expect("windows");
        assert_eq!(windows.len(), 3);
        let chunks = split_wav_into_chunks(&wav, &windows, &work.path().join("chunks"))
            .expect("split");

        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[0].start_ms, 0);
        assert_eq!(chunks[0].end_ms, 1_500);
        assert_eq!(chunks[1].start_ms, 1_000);
        assert_eq!(chunks[2].end_ms, 3_000);

        let source = read_wav_data(&wav);
        for chunk in &chunks {
            let data = read_wav_data(&chunk.path);
            let expected_len = (chunk.end_ms - chunk.start_ms) as u64 * BYTES_PER_MS;
            assert_eq!(data.len() as u64, expected_len);

            let source_start = chunk.start_ms as usize * BYTES_PER_MS as usize;
            assert_eq!(
                data,
                &source[source_start..source_start + data.len()],
                "chunk {} bytes must match its source range",
                chunk.chunk_index
            );
        }

        // Overlapping region is byte-identical between neighbours.
        let first = read_wav_data(&chunks[0].path);
        let second = read_wav_data(&chunks[1].path);
        let overlap_bytes = 500 * BYTES_PER_MS as usize;
        assert_eq!(&first[first.len() - overlap_bytes..], &second[..overlap_bytes]);
    }

    #[test]
    fn split_wav_rejects_non_normalized_audio() {
        let work = TempWorkDir::new("athanscribe-split-bad").expect("temp dir");
        let wav = work.path().join("stereo.wav");
        // 44.1 kHz stereo header with no data.
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&36u32.to_le_bytes());
        bytes.extend_from_slice(b"WAVE");
        bytes.extend_from_slice(b"fmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&44_100u32.to_le_bytes());
        bytes.extend_from_slice(&176_400u32.to_le_bytes());
        bytes.extend_from_slice(&4u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&0u32.to_le_bytes());
        std::fs::write(&wav, bytes).expect("write");

        let err = split_wav_into_chunks(&wav, &[], work.path()).expect_err("must reject");
        assert!(matches!(err, CoreError::InvalidAudio(_)), "got {err:?}");
    }

    #[test]
    fn temp_work_dir_is_removed_on_drop() {
        let path;
        {
            let dir = TempWorkDir::new("athanscribe-temp").expect("temp dir");
            path = dir.path().to_path_buf();
            assert!(path.exists());
        }
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn missing_tool_reports_clear_error() {
        let err = run_tool("definitely-not-a-real-tool-xyz", &[], None)
            .await
            .expect_err("must fail");
        let message = err.to_string();
        match &err {
            CoreError::ToolMissing(tool) => assert_eq!(tool, "definitely-not-a-real-tool-xyz"),
            other => panic!("unexpected error: {other:?}"),
        }
        assert!(message.contains("not found"));
    }

    #[tokio::test]
    async fn cancelled_token_aborts_before_spawning() {
        let token = CancelToken::new();
        assert!(!token.is_cancelled());
        token.cancel();
        assert!(token.is_cancelled());
        token.cancelled().await;

        let err = run_tool("ffprobe", &[], Some(&token))
            .await
            .expect_err("must cancel");
        assert!(matches!(err, CoreError::Cancelled));

        let work = TempWorkDir::new("athanscribe-cancel").expect("temp dir");
        let err = preprocess_audio(
            Path::new("/nonexistent/audio.wav"),
            work.path(),
            &ChunkConfig::default(),
            Some(&token),
        )
        .await
        .expect_err("must cancel");
        assert!(matches!(err, CoreError::Cancelled));
    }

    #[tokio::test]
    async fn probe_and_transcode_with_ffmpeg_when_available() {
        if !has_tool("ffprobe") || !has_tool("ffmpeg") {
            eprintln!("skipping: ffprobe/ffmpeg not installed");
            return;
        }

        let work = TempWorkDir::new("athanscribe-ffmpeg").expect("temp dir");
        let input = work.path().join("input.wav");
        write_test_wav(&input, 2_000);

        let probe = probe_audio(&input, None).await.expect("probe");
        assert!((1_900..=2_100).contains(&probe.duration_ms), "{probe:?}");
        assert_eq!(probe.sample_rate, 16_000);
        assert_eq!(probe.channels, 1);

        let output = work.path().join("normalized.wav");
        transcode_to_normalized_wav(&input, &output, None)
            .await
            .expect("transcode");
        assert!(output.exists());

        let prepared = preprocess_audio(&input, &work.path().join("prep"), &ChunkConfig::default(), None)
            .await
            .expect("preprocess");
        assert_eq!(prepared.chunks.len(), 1);
        assert_eq!(prepared.chunks[0].start_ms, 0);
        assert_eq!(prepared.chunks[0].end_ms, prepared.probe.duration_ms);
        assert!(prepared.chunks[0].path.exists());
    }

    #[cfg(unix)]
    fn write_executable(dir: &Path, name: &str, executable: bool) {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, b"#!/bin/sh\nexit 0\n").expect("write tool stub");
        let mode = if executable { 0o755 } else { 0o644 };
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode))
            .expect("chmod tool stub");
    }

    #[test]
    fn preflight_reports_missing_tools_with_platform_guidance() {
        let work = TempWorkDir::new("athanscribe-preflight").expect("temp dir");

        // Nothing in an empty PATH: both tools are reported by name.
        let empty = preflight_tools_in(&[work.path().join("empty")], "macos");
        assert!(!empty.is_ready());
        assert_eq!(empty.missing, vec!["ffprobe", "ffmpeg"]);
        let message = empty.message.as_deref().unwrap_or_default();
        assert!(message.contains("required tool `ffprobe` was not found on PATH"), "{message}");
        assert!(message.contains("required tool `ffmpeg` was not found on PATH"), "{message}");
        assert!(empty.guidance.contains("brew install ffmpeg"), "{}", empty.guidance);
        assert!(empty.guidance.contains("/opt/homebrew/bin"), "{}", empty.guidance);

        // Platform-specific guidance.
        let linux = preflight_tools_in(&[], "linux");
        assert!(linux.guidance.contains("apt install ffmpeg"), "{}", linux.guidance);
        assert!(linux.guidance.contains("dnf install ffmpeg"), "{}", linux.guidance);
        let windows = preflight_tools_in(&[], "windows");
        assert!(windows.guidance.contains("ffmpeg.org"), "{}", windows.guidance);
        assert!(windows.guidance.contains("ffmpeg.exe"), "{}", windows.guidance);
        let other = preflight_tools_in(&[], "plan9");
        assert!(other.guidance.contains("ffmpeg.org"), "{}", other.guidance);

        // Only the missing executable is named when the other one is present.
        #[cfg(unix)]
        {
            let bin = work.path().join("bin");
            std::fs::create_dir_all(&bin).expect("bin dir");
            write_executable(&bin, "ffmpeg", true);
            let only_probe = preflight_tools_in(std::slice::from_ref(&bin), "macos");
            assert_eq!(only_probe.missing, vec!["ffprobe"]);
            let message = only_probe.message.as_deref().unwrap_or_default();
            assert!(message.contains("`ffprobe`"), "{message}");
            assert!(!message.contains("`ffmpeg`"), "{message}");

            // A non-executable file does not count as installed.
            write_executable(&bin, "ffprobe", false);
            let not_exec = preflight_tools_in(std::slice::from_ref(&bin), "macos");
            assert_eq!(not_exec.missing, vec!["ffprobe"]);
        }

        // A directory named like the tool does not count either.
        let dir_named_tool = work.path().join("dir-named-tool");
        std::fs::create_dir_all(dir_named_tool.join("ffmpeg")).expect("tool-named dir");
        std::fs::create_dir_all(dir_named_tool.join("ffprobe")).expect("tool-named dir");
        let dirs_only = preflight_tools_in(std::slice::from_ref(&dir_named_tool), "linux");
        assert_eq!(dirs_only.missing, vec!["ffprobe", "ffmpeg"]);
    }

    #[test]
    fn tool_search_dirs_keep_path_order_and_append_platform_dirs() {
        let dirs = tool_search_dirs();
        if let Some(path) = std::env::var_os("PATH") {
            let path_dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
            assert!(dirs.len() >= path_dirs.len());
            for (index, dir) in path_dirs.iter().enumerate() {
                assert_eq!(&dirs[index], dir);
            }
        }
        #[cfg(target_os = "macos")]
        {
            let extra = extra_tool_dirs();
            for dir in extra {
                assert!(dirs.contains(&dir));
            }
        }
    }

    #[test]
    fn preflight_is_ready_when_both_tools_exist() {
        let work = TempWorkDir::new("athanscribe-preflight-ok").expect("temp dir");
        #[cfg(unix)]
        {
            write_executable(work.path(), "ffprobe", true);
            write_executable(work.path(), "ffmpeg", true);
            let ready = preflight_tools_in(&[work.path().to_path_buf()], "linux");
            assert!(ready.is_ready());
            assert!(ready.missing.is_empty());
            assert!(ready.message.is_none());
            assert!(ready.guidance.contains("ffmpeg"));
        }
        #[cfg(not(unix))]
        {
            std::fs::write(work.path().join("ffprobe.exe"), b"stub").expect("stub");
            std::fs::write(work.path().join("ffmpeg.exe"), b"stub").expect("stub");
            let ready = preflight_tools_in(&[work.path().to_path_buf()], "windows");
            assert!(ready.is_ready());
            assert!(ready.message.is_none());
        }
    }

    #[test]
    fn runtime_preflight_never_panics_and_reports_an_os_guidance() {
        let preflight = preflight_tools();
        assert!(!preflight.guidance.is_empty());
        assert_eq!(preflight.missing.is_empty(), preflight.message.is_none());
    }

    #[tokio::test]
    async fn probe_reports_invalid_input_clearly() {
        if !has_tool("ffprobe") {
            eprintln!("skipping: ffprobe not installed");
            return;
        }
        let err = probe_audio(Path::new("/nonexistent/does-not-exist.wav"), None)
            .await
            .expect_err("must fail");
        assert!(matches!(err, CoreError::CommandFailed { .. }), "got {err:?}");
    }
}
