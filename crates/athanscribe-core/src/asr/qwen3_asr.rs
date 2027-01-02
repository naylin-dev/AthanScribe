//! Qwen3-ASR GGUF backend via a locally spawned llama.cpp `llama-server`.
//!
//! One server is started per job in [`Transcriber::begin_job`] with the main
//! GGUF model and its multimodal projector (`--mmproj`), using CPU defaults
//! and forwarding the model's extra arguments. Each normalized 16 kHz WAV
//! chunk is POSTed as multipart form data to the OpenAI-compatible
//! `/v1/audio/transcriptions` endpoint and mapped to one transcript segment
//! with the chunk's timestamps. No Python is required.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;

use crate::asr::{
    ChunkTranscription, Interruptible, TranscribedSegment, Transcriber, TranscriptionRequest,
    parse_timeout_override, run_interruptible, stderr_detail, terminate_child,
};
use crate::audio::CancelToken;
use crate::error::{CoreError, Result};
use crate::models::new_id;

/// Environment variable overriding the `llama-server` executable path.
pub const LLAMA_SERVER_ENV: &str = "ATHANSCRIBE_LLAMA_SERVER";
/// Environment variable overriding the per-chunk timeout, in seconds.
pub const QWEN3_TIMEOUT_ENV: &str = "ATHANSCRIBE_QWEN3_TIMEOUT_SECS";
/// Default per-chunk timeout when none is configured (same as the sidecar).
pub const DEFAULT_QWEN3_TIMEOUT: Duration = Duration::from_secs(600);
/// Default executable name looked up on `PATH`.
const DEFAULT_LLAMA_SERVER: &str = "llama-server";
/// Maximum captured server stderr included in error messages.
const STDERR_LIMIT: usize = 8192;
/// Delay between health-endpoint polls while the server loads.
const HEALTH_POLL_INTERVAL: Duration = Duration::from_millis(50);
/// Upper bound for one health-endpoint request attempt.
const HEALTH_REQUEST_TIMEOUT: Duration = Duration::from_millis(500);

fn default_qwen3_timeout() -> Duration {
    let Ok(value) = std::env::var(QWEN3_TIMEOUT_ENV) else {
        return DEFAULT_QWEN3_TIMEOUT;
    };
    parse_timeout_override(Some(&value)).unwrap_or_else(|| {
        eprintln!(
            "athanscribe: ignoring invalid {QWEN3_TIMEOUT_ENV}=`{value}`; using {} s",
            DEFAULT_QWEN3_TIMEOUT.as_secs()
        );
        DEFAULT_QWEN3_TIMEOUT
    })
}

fn llama_server_program_from(value: Option<&str>) -> String {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(DEFAULT_LLAMA_SERVER)
        .to_string()
}

fn llama_server_program() -> String {
    let value = std::env::var(LLAMA_SERVER_ENV).ok();
    llama_server_program_from(value.as_deref())
}

/// One running llama.cpp server process for a job.
struct LlamaServer {
    child: tokio::process::Child,
    base_url: String,
    api_key: String,
    stderr: Arc<Mutex<Vec<u8>>>,
    stderr_task: Option<tokio::task::JoinHandle<()>>,
}

/// Native llama.cpp executor for Qwen3-ASR GGUF models with an mmproj GGUF.
///
/// The server session is stored on this instance, so one instance serves one
/// job at a time; run concurrent jobs with separate instances.
pub struct Qwen3AsrTranscriber {
    /// Local main GGUF model file.
    pub main_path: PathBuf,
    /// Local multimodal projector (`mmproj`) GGUF file.
    pub mmproj_path: PathBuf,
    /// `llama-server` executable (from `ATHANSCRIBE_LLAMA_SERVER` or PATH).
    pub program: String,
    /// Extra arguments forwarded to `llama-server` after the CPU defaults
    /// (for example `-ngl 99 --mmproj-offload` to opt into GPU offload).
    pub args: Vec<String>,
    /// Per-chunk timeout; defaults to [`DEFAULT_QWEN3_TIMEOUT`] (or
    /// `ATHANSCRIBE_QWEN3_TIMEOUT_SECS` when set).
    pub timeout: Option<Duration>,
    session: Mutex<Option<LlamaServer>>,
}

impl std::fmt::Debug for Qwen3AsrTranscriber {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Qwen3AsrTranscriber")
            .field("main_path", &self.main_path)
            .field("mmproj_path", &self.mmproj_path)
            .field("program", &self.program)
            .field("args", &self.args)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl Clone for Qwen3AsrTranscriber {
    fn clone(&self) -> Self {
        Self {
            main_path: self.main_path.clone(),
            mmproj_path: self.mmproj_path.clone(),
            program: self.program.clone(),
            args: self.args.clone(),
            timeout: self.timeout,
            session: Mutex::new(None),
        }
    }
}

impl PartialEq for Qwen3AsrTranscriber {
    fn eq(&self, other: &Self) -> bool {
        self.main_path == other.main_path
            && self.mmproj_path == other.mmproj_path
            && self.program == other.program
            && self.args == other.args
            && self.timeout == other.timeout
    }
}

impl Eq for Qwen3AsrTranscriber {}

impl Qwen3AsrTranscriber {
    /// Build a Qwen3-ASR transcriber for a main GGUF and its projector GGUF.
    pub fn new(main_path: impl Into<PathBuf>, mmproj_path: impl Into<PathBuf>) -> Self {
        Self {
            main_path: main_path.into(),
            mmproj_path: mmproj_path.into(),
            program: llama_server_program(),
            args: Vec::new(),
            timeout: Some(default_qwen3_timeout()),
            session: Mutex::new(None),
        }
    }

    /// Override the `llama-server` executable path.
    pub fn with_program(mut self, program: impl Into<String>) -> Self {
        self.program = program.into();
        self
    }

    /// Append an extra argument forwarded to `llama-server`.
    pub fn with_arg(mut self, arg: impl Into<String>) -> Self {
        self.args.push(arg.into());
        self
    }

    /// Abort a chunk if the request exceeds `timeout`.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    fn lock_session(&self) -> MutexGuard<'_, Option<LlamaServer>> {
        match self.session.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn timeout_error(&self, chunk_index: u32) -> CoreError {
        let timeout = self.timeout.unwrap_or_default();
        CoreError::Asr(format!(
            "llama-server timed out after {} ms on chunk {}; raise {} to allow longer chunks",
            timeout.as_millis(),
            chunk_index,
            QWEN3_TIMEOUT_ENV
        ))
    }

    /// Spawn `llama-server` for this model and wait for `/health` to be ready.
    async fn start_server(&self, cancel: Option<&CancelToken>) -> Result<LlamaServer> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .map_err(|err| CoreError::Network(format!("could not create HTTP client: {err}")))?;
        let api_key = format!("athanscribe-{}", new_id());
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|err| {
                CoreError::Asr(format!(
                    "could not allocate a local port for llama-server: {err}"
                ))
            })?;
            listener
                .local_addr()
                .map_err(|err| {
                    CoreError::Asr(format!(
                        "could not read the allocated llama-server port: {err}"
                    ))
                })?
                .port()
        };

        let mut command = tokio::process::Command::new(&self.program);
        command
            .arg("-m")
            .arg(&self.main_path)
            .arg("--mmproj")
            .arg(&self.mmproj_path)
            // CPU defaults: llama.cpp otherwise offloads every layer and the
            // projector to Metal/GPU, which can run out of memory on smaller
            // Macs. Model extra args follow, so `-ngl 99 --mmproj-offload`
            // opts back into GPU offload.
            .arg("-ngl")
            .arg("0")
            .arg("--no-mmproj-offload")
            .arg("--host")
            .arg("127.0.0.1")
            .arg("--port")
            .arg(port.to_string())
            .args(&self.args)
            // A per-job random API key binds local HTTP requests to the server
            // started for this job; the key is appended last so user flags do
            // not replace it.
            .arg("--api-key")
            .arg(&api_key)
            // llama-server only reads local files; it has no need for the
            // Hugging Face token used by the repository client.
            .env_remove("HF_TOKEN")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound => {
                let label = if self.program == DEFAULT_LLAMA_SERVER {
                    "`llama-server`".to_string()
                } else {
                    format!("`llama-server` (`{}`)", self.program)
                };
                CoreError::Asr(format!(
                    "{label} was not found; install llama.cpp with `brew install llama.cpp` or set {LLAMA_SERVER_ENV}"
                ))
            }
            _ => CoreError::Io(err),
        })?;

        let stderr: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let stderr_task = child.stderr.take().map(|mut pipe| {
            let buffer = Arc::clone(&stderr);
            tokio::spawn(async move {
                use tokio::io::AsyncReadExt;
                let mut chunk = [0u8; 2048];
                loop {
                    match pipe.read(&mut chunk).await {
                        Ok(0) | Err(_) => break,
                        Ok(read) => {
                            if let Ok(mut guard) = buffer.lock() {
                                guard.extend_from_slice(&chunk[..read]);
                                if guard.len() > STDERR_LIMIT {
                                    let cut = guard.len() - STDERR_LIMIT;
                                    guard.drain(..cut);
                                }
                            }
                        }
                    }
                }
            })
        });
        let mut stderr_task = stderr_task;

        let base_url = format!("http://127.0.0.1:{port}");
        let health_url = format!("{base_url}/health");
        let timeout = self.timeout.unwrap_or(DEFAULT_QWEN3_TIMEOUT);
        let started_at = tokio::time::Instant::now();

        loop {
            if cancel.is_some_and(CancelToken::is_cancelled) {
                terminate_startup(&mut child, &mut stderr_task).await;
                return Err(CoreError::Cancelled);
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    await_stderr_task(stderr_task.take()).await;
                    return Err(CoreError::Asr(format!(
                        "llama-server exited during startup ({status}): {}",
                        stderr_detail(&stderr)
                    )));
                }
                Ok(None) => {}
                Err(err) => {
                    terminate_startup(&mut child, &mut stderr_task).await;
                    return Err(CoreError::Io(err));
                }
            }
            let elapsed = started_at.elapsed();
            if elapsed >= timeout {
                terminate_startup(&mut child, &mut stderr_task).await;
                return Err(CoreError::Asr(format!(
                    "llama-server did not become healthy within {} ms; raise {} to allow a slower model load ({})",
                    timeout.as_millis(),
                    QWEN3_TIMEOUT_ENV,
                    stderr_detail(&stderr)
                )));
            }
            let remaining = timeout.saturating_sub(elapsed);
            let attempt_timeout = remaining.min(HEALTH_REQUEST_TIMEOUT);
            let attempt = async {
                match client.get(&health_url).bearer_auth(&api_key).send().await {
                    Ok(response) => response.status().is_success(),
                    Err(_) => false,
                }
            };
            match run_interruptible(attempt, cancel, Some(attempt_timeout)).await {
                Interruptible::Cancelled => {
                    terminate_startup(&mut child, &mut stderr_task).await;
                    return Err(CoreError::Cancelled);
                }
                Interruptible::Done(true) => {
                    return Ok(LlamaServer {
                        child,
                        base_url,
                        api_key,
                        stderr,
                        stderr_task,
                    });
                }
                Interruptible::TimedOut | Interruptible::Done(false) => {}
            }
            match run_interruptible(tokio::time::sleep(HEALTH_POLL_INTERVAL), cancel, None).await {
                Interruptible::Cancelled => {
                    terminate_startup(&mut child, &mut stderr_task).await;
                    return Err(CoreError::Cancelled);
                }
                Interruptible::TimedOut | Interruptible::Done(()) => {}
            }
        }
    }
}

async fn await_stderr_task(task: Option<tokio::task::JoinHandle<()>>) {
    let Some(mut task) = task else {
        return;
    };
    if tokio::time::timeout(Duration::from_secs(2), &mut task)
        .await
        .is_err()
    {
        task.abort();
    }
}

async fn terminate_startup(
    child: &mut tokio::process::Child,
    stderr_task: &mut Option<tokio::task::JoinHandle<()>>,
) {
    terminate_child(child).await;
    await_stderr_task(stderr_task.take()).await;
}

async fn terminate_server(server: &mut LlamaServer) {
    terminate_child(&mut server.child).await;
    await_stderr_task(server.stderr_task.take()).await;
}

fn body_preview(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let preview: String = text.trim().chars().take(200).collect();
    if preview.is_empty() {
        "no response body".to_string()
    } else {
        preview
    }
}

#[derive(Debug, Deserialize)]
struct LlamaTranscriptionResponse {
    #[serde(default)]
    text: Option<String>,
}

fn build_multipart_body(boundary: &str, filename: &str, audio: &[u8]) -> Vec<u8> {
    let header = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: audio/wav\r\n\r\n"
    );
    let footer = format!("\r\n--{boundary}--\r\n");
    let mut body = Vec::with_capacity(header.len() + audio.len() + footer.len());
    body.extend_from_slice(header.as_bytes());
    body.extend_from_slice(audio);
    body.extend_from_slice(footer.as_bytes());
    body
}

#[async_trait]
impl Transcriber for Qwen3AsrTranscriber {
    fn name(&self) -> &str {
        "qwen3-asr-llama-server"
    }

    async fn begin_job(&self, cancel: Option<&CancelToken>) -> Result<()> {
        let stale = self.lock_session().take();
        if let Some(mut stale) = stale {
            terminate_server(&mut stale).await;
        }
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err(CoreError::Cancelled);
        }
        if !self.main_path.is_file() {
            return Err(CoreError::Model(format!(
                "Qwen3-ASR main GGUF file not found at `{}`; download or re-register the model",
                self.main_path.display()
            )));
        }
        if !self.mmproj_path.is_file() {
            return Err(CoreError::Model(format!(
                "Qwen3-ASR projector GGUF file not found at `{}`; download or re-register the model",
                self.mmproj_path.display()
            )));
        }
        let server = self.start_server(cancel).await?;
        *self.lock_session() = Some(server);
        Ok(())
    }

    async fn end_job(&self) {
        let server = self.lock_session().take();
        if let Some(mut server) = server {
            terminate_server(&mut server).await;
        }
    }

    async fn transcribe(
        &self,
        request: &TranscriptionRequest,
        cancel: Option<&CancelToken>,
    ) -> Result<ChunkTranscription> {
        if cancel.is_some_and(CancelToken::is_cancelled) {
            let server = self.lock_session().take();
            if let Some(mut server) = server {
                terminate_server(&mut server).await;
            }
            return Err(CoreError::Cancelled);
        }
        if !request.audio_path.is_file() {
            return Err(CoreError::Asr(format!(
                "audio chunk not found at `{}` (chunk {})",
                request.audio_path.display(),
                request.chunk_index
            )));
        }
        let audio = tokio::fs::read(&request.audio_path).await.map_err(|err| {
            CoreError::Asr(format!(
                "could not read audio chunk `{}` (chunk {}): {err}",
                request.audio_path.display(),
                request.chunk_index
            ))
        })?;
        let boundary = format!("athanscribe-{}", new_id());
        let filename = request
            .audio_path
            .file_name()
            .map(|name| name.to_string_lossy().replace('"', "_"))
            .unwrap_or_else(|| "chunk.wav".to_string());
        let body = build_multipart_body(&boundary, &filename, &audio);
        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .map_err(|err| CoreError::Network(format!("could not create HTTP client: {err}")))?;
        let mut server = match self.lock_session().take() {
            Some(server) => server,
            None => {
                return Err(CoreError::Asr(
                    "llama-server is not running for this job; call begin_job before transcribing"
                        .to_string(),
                ));
            }
        };
        let url = format!("{}/v1/audio/transcriptions", server.base_url);
        let request_future = async {
            let response = client
                .post(&url)
                .bearer_auth(&server.api_key)
                .header(
                    reqwest::header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(body)
                .send()
                .await?;
            let status = response.status();
            let bytes = response.bytes().await?;
            Ok::<_, reqwest::Error>((status, bytes))
        };
        match run_interruptible(request_future, cancel, self.timeout).await {
            Interruptible::Cancelled => {
                terminate_server(&mut server).await;
                Err(CoreError::Cancelled)
            }
            Interruptible::TimedOut => {
                terminate_server(&mut server).await;
                Err(self.timeout_error(request.chunk_index))
            }
            Interruptible::Done(Err(err)) => {
                terminate_server(&mut server).await;
                Err(CoreError::Asr(format!(
                    "llama-server request failed on chunk {}: {err}: {}",
                    request.chunk_index,
                    stderr_detail(&server.stderr)
                )))
            }
            Interruptible::Done(Ok((status, bytes))) => {
                if !status.is_success() {
                    let preview = body_preview(&bytes);
                    terminate_server(&mut server).await;
                    return Err(CoreError::Asr(format!(
                        "llama-server returned HTTP {status} on chunk {}: {preview}; {}",
                        request.chunk_index,
                        stderr_detail(&server.stderr)
                    )));
                }
                let parsed = match serde_json::from_slice::<LlamaTranscriptionResponse>(&bytes) {
                    Ok(parsed) => parsed,
                    Err(err) => {
                        let preview = body_preview(&bytes);
                        terminate_server(&mut server).await;
                        return Err(CoreError::Asr(format!(
                            "invalid llama-server transcription response on chunk {}: {err} (started with: {preview})",
                            request.chunk_index
                        )));
                    }
                };
                let Some(text) = parsed.text else {
                    terminate_server(&mut server).await;
                    return Err(CoreError::Asr(format!(
                        "llama-server response on chunk {} did not include text",
                        request.chunk_index
                    )));
                };
                *self.lock_session() = Some(server);
                let text = text.trim().to_string();
                if text.is_empty() {
                    return Ok(ChunkTranscription::default());
                }
                Ok(ChunkTranscription::new(vec![TranscribedSegment {
                    start_ms: request.start_ms,
                    end_ms: request.end_ms,
                    text,
                    speaker: None,
                }]))
            }
        }
    }
}

#[cfg(test)]
mod config_tests {
    use super::*;

    #[test]
    fn llama_server_program_uses_trimmed_env_value_or_default() {
        assert_eq!(llama_server_program_from(None), "llama-server");
        assert_eq!(llama_server_program_from(Some("   ")), "llama-server");
        assert_eq!(
            llama_server_program_from(Some(" /opt/llama.cpp/llama-server ")),
            "/opt/llama.cpp/llama-server"
        );
    }

    #[test]
    fn timeout_override_parses_seconds_and_ignores_invalid_values() {
        assert_eq!(
            parse_timeout_override(Some("900")),
            Some(Duration::from_secs(900))
        );
        assert_eq!(
            parse_timeout_override(Some(" 45 ")),
            Some(Duration::from_secs(45))
        );
        assert_eq!(parse_timeout_override(Some("0")), None);
        assert_eq!(parse_timeout_override(Some("abc")), None);
        assert_eq!(parse_timeout_override(None), None);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::audio::TempWorkDir;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::process::Command;

    const STUB_SERVER: &str = r#"#!/usr/bin/env python3
import argparse, json, os, socketserver, sys, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

parser = argparse.ArgumentParser()
parser.add_argument("-m", "--model", default=None)
parser.add_argument("--mmproj", default=None)
parser.add_argument("--host", default="127.0.0.1")
parser.add_argument("--port", type=int, required=True)
parser.add_argument("--mode", default="ok")
parser.add_argument("--body-out", default=None)
parser.add_argument("--started-file", default=None)
parser.add_argument("--pid-file", default=None)
parser.add_argument("--args-out", default=None)
parser.add_argument("--api-key", default=None)
parser.add_argument("--port-file", default=None)
args, _extras = parser.parse_known_args()
if args.pid_file:
    with open(args.pid_file, "w") as fh:
        fh.write(str(os.getpid()))
if args.args_out:
    with open(args.args_out, "w") as fh:
        json.dump(sys.argv[1:], fh)
if args.mode == "crash":
    sys.stderr.write("model load exploded\n")
    sys.stderr.flush()
    sys.exit(3)

health_count = [0]

class Handler(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def authorized(self):
        expected = f"Bearer {args.api_key}" if args.api_key else None
        return expected is not None and self.headers.get("Authorization", "") == expected

    def do_GET(self):
        if not self.authorized():
            self.send_response(401)
            self.end_headers()
            return
        if self.path != "/health":
            self.send_response(404)
            self.end_headers()
            return
        health_count[0] += 1
        if args.mode == "slow-health" and health_count[0] < 3:
            self.send_response(503)
            self.end_headers()
            self.wfile.write(b"loading")
            return
        if args.mode == "never-healthy":
            self.send_response(503)
            self.end_headers()
            self.wfile.write(b"loading")
            return
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(b'{"status":"ok"}')

    def do_POST(self):
        if not self.authorized():
            self.send_response(401)
            self.end_headers()
            return
        if self.path != "/v1/audio/transcriptions":
            self.send_response(404)
            self.end_headers()
            return
        if args.started_file:
            with open(args.started_file, "w") as fh:
                fh.write("started")
        length = int(self.headers.get("Content-Length", "0"))
        body = self.rfile.read(length)
        if args.body_out:
            with open(args.body_out, "wb") as fh:
                fh.write(body)
            with open(args.body_out + ".ctype", "w") as fh:
                fh.write(self.headers.get("Content-Type", ""))
        if args.mode == "hang":
            time.sleep(30)
        if args.mode == "error":
            self.send_response(500)
            self.end_headers()
            self.wfile.write(b"server exploded")
            return
        text = "   " if args.mode == "empty" else "မင်္ဂလာပါ transcript"
        payload = json.dumps({"text": text}, ensure_ascii=False).encode("utf-8")
        try:
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)
        except BrokenPipeError:
            pass

class FastHTTPServer(ThreadingHTTPServer):
    def server_bind(self):
        # HTTPServer.server_bind does a reverse-DNS getfqdn() lookup, which can
        # stall CI runners; the stub only needs the local socket listening.
        socketserver.TCPServer.server_bind(self)
        host, port = self.server_address[:2]
        self.server_name = host
        self.server_port = port

server = FastHTTPServer((args.host, args.port), Handler)
if args.port_file:
    with open(args.port_file, "w") as fh:
        fh.write(str(server.server_address[1]))
server.serve_forever()
"#;

    struct Fixture {
        work: TempWorkDir,
        main: PathBuf,
        mmproj: PathBuf,
        script: PathBuf,
        audio: PathBuf,
    }

    fn fixture(name: &str) -> Fixture {
        let work = TempWorkDir::new(name).expect("temp dir");
        let main = work.path().join("model.gguf");
        fs::write(&main, b"main weights").expect("main");
        let mmproj = work.path().join("mmproj.gguf");
        fs::write(&mmproj, b"projector weights").expect("mmproj");
        let audio = work.path().join("chunk_0000.wav");
        fs::write(&audio, b"RIFF-audio-bytes").expect("audio");
        let script = work.path().join("stub_llama_server.py");
        fs::write(&script, STUB_SERVER).expect("stub");
        let mut permissions = fs::metadata(&script).expect("metadata").permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&script, permissions).expect("chmod");
        Fixture {
            work,
            main,
            mmproj,
            script,
            audio,
        }
    }

    fn request(audio: &Path, chunk_index: u32, start_ms: i64, end_ms: i64) -> TranscriptionRequest {
        TranscriptionRequest {
            chunk_index,
            audio_path: audio.to_path_buf(),
            start_ms,
            end_ms,
            language: "my".to_string(),
        }
    }

    fn read_pid(path: &Path) -> Option<u32> {
        fs::read_to_string(path).ok()?.trim().parse().ok()
    }

    fn process_alive(pid: u32) -> bool {
        Command::new("kill")
            .arg("-0")
            .arg(pid.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }

    async fn wait_for_file(path: &Path) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !path.exists() && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(path.exists(), "expected `{}` to appear", path.display());
    }

    #[tokio::test]
    async fn llama_server_waits_for_health_and_forwards_command_arguments() {
        crate::skip_test_if_missing_tool!(
            llama_server_waits_for_health_and_forwards_command_arguments,
            "python3",
            "python3 not installed"
        );
        let fx = fixture("athanscribe-llama-health");
        let args_out = fx.work.path().join("args.json");
        let pid_file = fx.work.path().join("pid.txt");
        let port_file = fx.work.path().join("port.txt");
        let transcriber = Qwen3AsrTranscriber::new(&fx.main, &fx.mmproj)
            .with_program(fx.script.to_string_lossy())
            .with_arg("--mode")
            .with_arg("slow-health")
            .with_arg("--args-out")
            .with_arg(args_out.to_string_lossy())
            .with_arg("--pid-file")
            .with_arg(pid_file.to_string_lossy())
            .with_arg("--port-file")
            .with_arg(port_file.to_string_lossy())
            .with_timeout(Duration::from_secs(20));
        transcriber
            .begin_job(None)
            .await
            .expect("health wait succeeds");
        let pid = read_pid(&pid_file).expect("stub wrote pid");
        assert!(process_alive(pid));
        wait_for_file(&port_file).await;
        let port: u16 = fs::read_to_string(&port_file)
            .expect("port file")
            .trim()
            .parse()
            .expect("stub port");
        let wrong_client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("client");
        let wrong_health = wrong_client
            .get(format!("http://127.0.0.1:{port}/health"))
            .bearer_auth("wrong-key")
            .send()
            .await
            .expect("wrong-key health");
        assert_eq!(wrong_health.status(), reqwest::StatusCode::UNAUTHORIZED);
        let wrong_transcribe = wrong_client
            .post(format!("http://127.0.0.1:{port}/v1/audio/transcriptions"))
            .bearer_auth("wrong-key")
            .body("probe")
            .send()
            .await
            .expect("wrong-key transcribe");
        assert_eq!(
            wrong_transcribe.status(),
            reqwest::StatusCode::UNAUTHORIZED
        );
        transcriber.end_job().await;
        assert!(!process_alive(pid), "end_job must kill and reap the server");

        let args = fs::read_to_string(&args_out).expect("args recorded");
        let parsed: serde_json::Value = serde_json::from_str(&args).expect("args json");
        let values: Vec<&str> = parsed
            .as_array()
            .expect("array")
            .iter()
            .filter_map(|value| value.as_str())
            .collect();
        let position = |flag: &str| values.iter().position(|value| *value == flag);
        let model_pos = position("-m").expect("-m flag");
        assert_eq!(values[model_pos + 1], fx.main.to_string_lossy());
        let mmproj_pos = position("--mmproj").expect("--mmproj flag");
        assert_eq!(values[mmproj_pos + 1], fx.mmproj.to_string_lossy());
        let host_pos = position("--host").expect("--host flag");
        assert_eq!(values[host_pos + 1], "127.0.0.1");
        let port_pos = position("--port").expect("--port flag");
        assert!(values[port_pos + 1].parse::<u16>().is_ok());
        let mode_pos = position("--mode").expect("--mode flag");
        let ngl_pos = position("-ngl").expect("-ngl flag");
        assert_eq!(values[ngl_pos + 1], "0", "CPU defaults disable GPU layers");
        let no_mmproj_pos = position("--no-mmproj-offload").expect("--no-mmproj-offload flag");
        assert!(
            ngl_pos < mode_pos && no_mmproj_pos < mode_pos,
            "extra args come after CPU defaults so users can override them"
        );
        let api_key_pos = position("--api-key").expect("--api-key flag");
        assert!(
            api_key_pos > mode_pos,
            "the per-job API key is appended after user args"
        );
        assert!(!values[api_key_pos + 1].is_empty());
        assert!(!process_alive(pid));
    }

    #[tokio::test]
    async fn qwen3_asr_posts_multipart_wav_and_maps_text_and_timestamps() {
        crate::skip_test_if_missing_tool!(
            qwen3_asr_posts_multipart_wav_and_maps_text_and_timestamps,
            "python3",
            "python3 not installed"
        );
        let fx = fixture("athanscribe-qwen3-transcribe");
        let body_out = fx.work.path().join("body.bin");
        let pid_file = fx.work.path().join("pid.txt");
        let transcriber = Qwen3AsrTranscriber::new(&fx.main, &fx.mmproj)
            .with_program(fx.script.to_string_lossy())
            .with_arg("--body-out")
            .with_arg(body_out.to_string_lossy())
            .with_arg("--pid-file")
            .with_arg(pid_file.to_string_lossy())
            .with_timeout(Duration::from_secs(20));
        transcriber.begin_job(None).await.expect("begin job");
        let pid = read_pid(&pid_file).expect("pid");

        let first = transcriber
            .transcribe(&request(&fx.audio, 0, 0, 60_000), None)
            .await
            .expect("chunk 0");
        assert_eq!(first.segments.len(), 1);
        assert_eq!(first.segments[0].text, "မင်္ဂလာပါ transcript");
        assert_eq!(first.segments[0].start_ms, 0);
        assert_eq!(first.segments[0].end_ms, 60_000);
        assert_eq!(first.segments[0].speaker, None);

        let second = transcriber
            .transcribe(&request(&fx.audio, 1, 58_000, 118_000), None)
            .await
            .expect("chunk 1");
        assert_eq!(second.segments.len(), 1);
        assert_eq!(second.segments[0].start_ms, 58_000);
        assert_eq!(second.segments[0].end_ms, 118_000);
        assert!(process_alive(pid), "one server stays up for the whole job");

        let body = fs::read(&body_out).expect("body recorded");
        let body_text = String::from_utf8_lossy(&body);
        assert!(body_text.contains("Content-Disposition: form-data; name=\"file\""));
        assert!(body_text.contains("filename=\"chunk_0000.wav\""));
        assert!(body_text.contains("Content-Type: audio/wav"));
        assert!(
            body.windows(b"RIFF-audio-bytes".len())
                .any(|w| w == b"RIFF-audio-bytes"),
            "raw WAV bytes are uploaded"
        );
        assert!(
            !body_text.contains("name=\"language\""),
            "language is left to the model"
        );
        let content_type =
            fs::read_to_string(format!("{}.ctype", body_out.display())).expect("ctype");
        assert!(
            content_type.starts_with("multipart/form-data; boundary=athanscribe-"),
            "{content_type}"
        );

        transcriber.end_job().await;
        assert!(!process_alive(pid), "end_job reaps the server");
    }

    #[tokio::test]
    async fn qwen3_asr_empty_text_produces_no_segment() {
        crate::skip_test_if_missing_tool!(
            qwen3_asr_empty_text_produces_no_segment,
            "python3",
            "python3 not installed"
        );
        let fx = fixture("athanscribe-qwen3-empty");
        let transcriber = Qwen3AsrTranscriber::new(&fx.main, &fx.mmproj)
            .with_program(fx.script.to_string_lossy())
            .with_arg("--mode")
            .with_arg("empty")
            .with_timeout(Duration::from_secs(20));
        transcriber.begin_job(None).await.expect("begin job");
        let result = transcriber
            .transcribe(&request(&fx.audio, 0, 0, 1_000), None)
            .await
            .expect("empty result");
        assert!(result.segments.is_empty());
        transcriber.end_job().await;
    }

    #[tokio::test]
    async fn qwen3_asr_startup_failure_reports_stderr_and_missing_binary_is_actionable() {
        crate::skip_test_if_missing_tool!(
            qwen3_asr_startup_failure_reports_stderr_and_missing_binary_is_actionable,
            "python3",
            "python3 not installed"
        );
        let fx = fixture("athanscribe-qwen3-startup");
        let pid_file = fx.work.path().join("pid.txt");
        let transcriber = Qwen3AsrTranscriber::new(&fx.main, &fx.mmproj)
            .with_program(fx.script.to_string_lossy())
            .with_arg("--mode")
            .with_arg("crash")
            .with_arg("--pid-file")
            .with_arg(pid_file.to_string_lossy());
        let err = transcriber
            .begin_job(None)
            .await
            .expect_err("startup fails");
        let message = err.to_string();
        assert!(message.contains("exited during startup"), "{message}");
        assert!(message.contains("model load exploded"), "{message}");
        if let Some(pid) = read_pid(&pid_file) {
            assert!(!process_alive(pid), "crashed server is reaped");
        }

        let missing_binary = Qwen3AsrTranscriber::new(&fx.main, &fx.mmproj)
            .with_program("definitely-not-a-llama-server-xyz");
        let err = missing_binary
            .begin_job(None)
            .await
            .expect_err("missing binary");
        let message = err.to_string();
        assert!(message.contains("llama-server"), "{message}");
        assert!(message.contains("brew install llama.cpp"), "{message}");
        assert!(message.contains(LLAMA_SERVER_ENV), "{message}");

        let missing_projector =
            Qwen3AsrTranscriber::new(&fx.main, fx.work.path().join("gone.gguf"))
                .with_program(fx.script.to_string_lossy());
        let err = missing_projector
            .begin_job(None)
            .await
            .expect_err("missing projector");
        assert!(matches!(err, CoreError::Model(ref m) if m.contains("projector GGUF")));

        let missing_main =
            Qwen3AsrTranscriber::new(fx.work.path().join("gone-main.gguf"), &fx.mmproj)
                .with_program(fx.script.to_string_lossy());
        let err = missing_main
            .begin_job(None)
            .await
            .expect_err("missing main");
        assert!(matches!(err, CoreError::Model(ref m) if m.contains("main GGUF")));
    }

    #[tokio::test]
    async fn qwen3_asr_health_timeout_reaps_server_and_names_setting() {
        crate::skip_test_if_missing_tool!(
            qwen3_asr_health_timeout_reaps_server_and_names_setting,
            "python3",
            "python3 not installed"
        );
        let fx = fixture("athanscribe-qwen3-health-timeout");
        let pid_file = fx.work.path().join("pid.txt");
        let transcriber = Qwen3AsrTranscriber::new(&fx.main, &fx.mmproj)
            .with_program(fx.script.to_string_lossy())
            .with_arg("--mode")
            .with_arg("never-healthy")
            .with_arg("--pid-file")
            .with_arg(pid_file.to_string_lossy())
            .with_timeout(Duration::from_millis(200));
        let err = transcriber
            .begin_job(None)
            .await
            .expect_err("health timeout");
        let message = err.to_string();
        assert!(message.contains("did not become healthy"), "{message}");
        assert!(message.contains(QWEN3_TIMEOUT_ENV), "{message}");
        if let Some(pid) = read_pid(&pid_file) {
            assert!(!process_alive(pid), "timed-out startup server is reaped");
        }
    }

    #[tokio::test]
    async fn qwen3_asr_chunk_timeout_names_chunk_and_reaps_server() {
        crate::skip_test_if_missing_tool!(
            qwen3_asr_chunk_timeout_names_chunk_and_reaps_server,
            "python3",
            "python3 not installed"
        );
        let fx = fixture("athanscribe-qwen3-timeout");
        let pid_file = fx.work.path().join("pid.txt");
        let mut transcriber = Qwen3AsrTranscriber::new(&fx.main, &fx.mmproj)
            .with_program(fx.script.to_string_lossy())
            .with_arg("--mode")
            .with_arg("hang")
            .with_arg("--pid-file")
            .with_arg(pid_file.to_string_lossy())
            .with_timeout(Duration::from_secs(20));
        transcriber.begin_job(None).await.expect("begin job");
        transcriber.timeout = Some(Duration::from_millis(250));
        let pid = read_pid(&pid_file).expect("pid");
        let started = std::time::Instant::now();
        let err = transcriber
            .transcribe(&request(&fx.audio, 3, 100_000, 160_000), None)
            .await
            .expect_err("chunk timeout");
        assert!(started.elapsed() < Duration::from_secs(10));
        let message = err.to_string();
        assert!(message.contains("timed out"), "{message}");
        assert!(message.contains("chunk 3"), "{message}");
        assert!(message.contains(QWEN3_TIMEOUT_ENV), "{message}");
        assert!(!process_alive(pid), "timed-out server is killed and reaped");
        transcriber.end_job().await;
    }

    #[tokio::test]
    async fn qwen3_asr_cancel_interrupts_request_and_reaps_server() {
        crate::skip_test_if_missing_tool!(
            qwen3_asr_cancel_interrupts_request_and_reaps_server,
            "python3",
            "python3 not installed"
        );
        let fx = fixture("athanscribe-qwen3-cancel");
        let started_file = fx.work.path().join("started.txt");
        let pid_file = fx.work.path().join("pid.txt");
        let transcriber = Arc::new(
            Qwen3AsrTranscriber::new(&fx.main, &fx.mmproj)
                .with_program(fx.script.to_string_lossy())
                .with_arg("--mode")
                .with_arg("hang")
                .with_arg("--started-file")
                .with_arg(started_file.to_string_lossy())
                .with_arg("--pid-file")
                .with_arg(pid_file.to_string_lossy()),
        );
        transcriber.begin_job(None).await.expect("begin job");
        let pid = read_pid(&pid_file).expect("pid");
        let cancel = CancelToken::new();
        let cancel_for_task = cancel.clone();
        let task_transcriber = Arc::clone(&transcriber);
        let audio = fx.audio.clone();
        let task = tokio::spawn(async move {
            let request = request(&audio, 2, 118_000, 178_000);
            task_transcriber
                .transcribe(&request, Some(&cancel_for_task))
                .await
        });
        wait_for_file(&started_file).await;
        cancel.cancel();
        let result = tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .expect("timeout")
            .expect("join");
        assert!(
            matches!(result, Err(CoreError::Cancelled)),
            "got {result:?}"
        );
        assert!(!process_alive(pid), "cancelled server is killed and reaped");
        transcriber.end_job().await;
    }
}
