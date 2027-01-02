//! Test-only support for structured skip reporting and canonical test ids.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;

pub(crate) const SKIP_LOG_ENV: &str = "ATHANSCRIBE_TEST_SKIP_LOG";
pub(crate) const REQUIRE_TEST_TOOLS_ENV: &str = "ATHANSCRIBE_REQUIRE_TEST_TOOLS";

#[derive(Debug, Serialize)]
struct SkipLogEntry {
    test_id: String,
    platform: String,
    tool: String,
    reason: String,
}

static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// Normalized platform name used in skip-log entries.
pub(crate) fn platform_name() -> &'static str {
    match std::env::consts::OS {
        "linux" => "linux",
        "macos" => "macos",
        "windows" => "windows",
        _ => "unknown",
    }
}

/// Whether the `ATHANSCRIBE_REQUIRE_TEST_TOOLS=1` strict mode is enabled.
pub(crate) fn require_test_tools() -> bool {
    std::env::var(REQUIRE_TEST_TOOLS_ENV)
        .map(|value| value.trim() == "1")
        .unwrap_or(false)
}

fn normalize_slashes(value: &str) -> String {
    value.replace('\\', "/")
}

fn is_absolute_like(path: &str) -> bool {
    path.starts_with('/')
        || (path.len() >= 3 && path.as_bytes()[1] == b':' && path.as_bytes()[2] == b'/')
}

/// Resolve a source file path to a repository-relative forward-slash path.
pub(crate) fn normalize_source_path(
    file: &str,
    repo_root: &Path,
    crate_manifest_dir: &Path,
) -> String {
    let root = normalize_slashes(&repo_root.to_string_lossy())
        .trim_end_matches('/')
        .to_string();
    let crate_dir = normalize_slashes(&crate_manifest_dir.to_string_lossy())
        .trim_end_matches('/')
        .to_string();
    let crate_relative = crate_dir
        .strip_prefix(&format!("{root}/"))
        .unwrap_or(&crate_dir)
        .trim_start_matches('/')
        .to_string();
    let mut file = normalize_slashes(file);
    while let Some(rest) = file.strip_prefix("./") {
        file = rest.to_string();
    }

    let relative = if is_absolute_like(&file) {
        if let Some(rest) = file.strip_prefix(&format!("{root}/")) {
            rest.to_string()
        } else if let Some(rest) = file.strip_prefix(&format!("{crate_dir}/")) {
            format!("{crate_relative}/{rest}")
        } else {
            file.trim_start_matches('/').to_string()
        }
    } else if file == crate_relative || file.starts_with(&format!("{crate_relative}/")) {
        file
    } else {
        format!("{crate_relative}/{file}")
    };

    relative.trim_end_matches('/').to_string()
}

fn canonical_test_id_with_roots(
    file: &str,
    module_path: &str,
    test_name: &str,
    repo_root: &Path,
    crate_manifest_dir: &Path,
) -> String {
    let source = normalize_source_path(file, repo_root, crate_manifest_dir);
    format!("{source}::{module_path}::{test_name}")
}

/// Canonical `<repo-relative path>::<module path>::<test name>` identity.
pub(crate) fn canonical_test_id(file: &str, module_path: &str, test_name: &str) -> String {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .unwrap_or(manifest_dir);
    canonical_test_id_with_roots(file, module_path, test_name, repo_root, manifest_dir)
}

fn version_arg(tool: &str) -> &'static str {
    if tool == "python3" {
        "--version"
    } else {
        "-version"
    }
}

/// Whether `tool` can be spawned, matching the existing test helper checks.
pub(crate) fn tool_available(tool: &str) -> bool {
    Command::new(tool)
        .arg(version_arg(tool))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok()
}

pub(crate) fn first_missing_tool<'a>(tools: &[&'a str]) -> Option<&'a str> {
    tools
        .iter()
        .copied()
        .find(|tool| !tool_available(tool))
}

/// Tri-state process liveness: only `Terminated` is confirmed termination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProcessLiveness {
    Alive,
    Terminated,
    Unknown,
}

fn classify_windows_open_failure(error_code: u32, invalid_parameter: u32) -> ProcessLiveness {
    if error_code == invalid_parameter {
        ProcessLiveness::Terminated
    } else {
        // ERROR_ACCESS_DENIED and any other OpenProcess failure are unknown.
        ProcessLiveness::Unknown
    }
}

fn classify_windows_exit_query(
    query_succeeded: bool,
    exit_code: u32,
    still_active: u32,
) -> ProcessLiveness {
    if !query_succeeded {
        ProcessLiveness::Unknown
    } else if exit_code == still_active {
        ProcessLiveness::Alive
    } else {
        ProcessLiveness::Terminated
    }
}

fn classify_unix_kill_result(
    succeeded: bool,
    error_code: Option<i32>,
    esrch: i32,
) -> ProcessLiveness {
    if succeeded {
        ProcessLiveness::Alive
    } else if error_code == Some(esrch) {
        ProcessLiveness::Terminated
    } else {
        // EPERM, EACCES, and any other kill error are unknown.
        ProcessLiveness::Unknown
    }
}

#[cfg(windows)]
struct HandleGuard(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl HandleGuard {
    fn new(handle: windows_sys::Win32::Foundation::HANDLE) -> Self {
        Self(handle)
    }
}

#[cfg(windows)]
impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the handle came from OpenProcess and is closed once by this guard.
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
}

#[cfg(windows)]
fn windows_process_liveness(pid: u32) -> ProcessLiveness {
    use windows_sys::Win32::Foundation::{ERROR_INVALID_PARAMETER, GetLastError, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    // SAFETY: OpenProcess only queries process metadata for `pid`.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        // SAFETY: GetLastError reads the calling thread's last error.
        let error = unsafe { GetLastError() };
        return classify_windows_open_failure(error, ERROR_INVALID_PARAMETER);
    }
    let _guard = HandleGuard::new(handle);
    let mut exit_code: u32 = 0;
    // SAFETY: `handle` is a valid process handle and `exit_code` is writable.
    let success = unsafe { GetExitCodeProcess(handle, &mut exit_code) };
    classify_windows_exit_query(success != 0, exit_code, STILL_ACTIVE as u32)
}

#[cfg(unix)]
fn unix_process_liveness(pid: u32) -> ProcessLiveness {
    // SAFETY: kill with signal 0 only checks process existence/permissions.
    let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if result == 0 {
        classify_unix_kill_result(true, None, libc::ESRCH)
    } else {
        let error = std::io::Error::last_os_error().raw_os_error();
        classify_unix_kill_result(false, error, libc::ESRCH)
    }
}

/// Query process liveness without treating unknown states as termination.
pub(crate) fn process_liveness(pid: u32) -> ProcessLiveness {
    #[cfg(windows)]
    {
        windows_process_liveness(pid)
    }
    #[cfg(unix)]
    {
        unix_process_liveness(pid)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        ProcessLiveness::Unknown
    }
}

fn wait_for_process_status<F>(
    mut read_status: F,
    timeout: Duration,
    poll_interval: Duration,
) -> ProcessLiveness
where
    F: FnMut() -> ProcessLiveness,
{
    let deadline = Instant::now() + timeout;
    loop {
        let status = read_status();
        if status == ProcessLiveness::Terminated || Instant::now() >= deadline {
            return status;
        }
        std::thread::sleep(poll_interval);
    }
}

/// Poll until confirmed termination or the bounded timeout, returning the last status.
pub(crate) fn wait_for_process_termination(pid: u32, timeout: Duration) -> ProcessLiveness {
    wait_for_process_status(
        || process_liveness(pid),
        timeout,
        Duration::from_millis(20),
    )
}

pub(crate) fn assert_process_alive(pid: u32, context: &str) {
    let status = process_liveness(pid);
    assert_eq!(
        status,
        ProcessLiveness::Alive,
        "{context}: process {pid} was {status:?}, expected Alive"
    );
}

/// Poll for confirmed termination; unknown or timed-out states fail the assertion.
pub(crate) fn assert_process_terminated(pid: u32, context: &str) {
    const TIMEOUT: Duration = Duration::from_secs(5);
    let status = wait_for_process_termination(pid, TIMEOUT);
    assert_eq!(
        status,
        ProcessLiveness::Terminated,
        "{context}: process {pid} was {status:?} after {TIMEOUT:?}, not confirmed Terminated"
    );
}

/// Sanitize a binary identifier for use in a per-binary log filename.
fn sanitize_binary_id(raw: &str) -> String {
    let sanitized: String = raw
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' || character == '_' {
                character
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.is_empty() {
        "test-binary".to_string()
    } else {
        sanitized
    }
}

/// Per-binary skip-log filename, unique across processes via PID.
pub(crate) fn skip_log_file_name(binary_id: &str, pid: u32) -> String {
    format!("{}-{pid}.jsonl", sanitize_binary_id(binary_id))
}

fn binary_identifier() -> String {
    let stem = std::env::current_exe()
        .ok()
        .and_then(|path| path.file_stem().map(|stem| stem.to_string_lossy().to_string()))
        .unwrap_or_else(|| "test-binary".to_string());
    sanitize_binary_id(&stem)
}

fn skip_log_dir_from_env() -> Option<PathBuf> {
    std::env::var_os(SKIP_LOG_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn write_entry_line(writer: &mut impl Write, path: &Path, line: &str) -> io::Result<()> {
    writer.write_all(line.as_bytes()).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("failed to write skip log file `{}`: {error}", path.display()),
        )
    })?;
    writer.write_all(b"\n").map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("failed to write skip log file `{}`: {error}", path.display()),
        )
    })?;
    writer.flush().map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("failed to flush skip log file `{}`: {error}", path.display()),
        )
    })?;
    Ok(())
}

fn append_skip_entry(log_dir: &Path, file_name: &str, entry: &SkipLogEntry) -> io::Result<()> {
    fs::create_dir_all(log_dir).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "failed to create skip log directory `{}`: {error}",
                log_dir.display()
            ),
        )
    })?;
    let path = log_dir.join(file_name);
    let line = serde_json::to_string(entry)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let _guard = WRITE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("failed to open skip log file `{}`: {error}", path.display()),
            )
        })?;
    write_entry_line(&mut file, &path, &line)?;
    Ok(())
}

/// Record one skip entry or panic if the configured skip log cannot be written.
pub(crate) fn record_skip(test_id: String, tool: &str, reason: &str) {
    let reason = reason.trim();
    let reason = if reason.is_empty() {
        "unspecified test prerequisite"
    } else {
        reason
    };
    let entry = SkipLogEntry {
        test_id: test_id.clone(),
        platform: platform_name().to_string(),
        tool: tool.to_string(),
        reason: reason.to_string(),
    };
    if let Some(log_dir) = skip_log_dir_from_env() {
        let file_name = skip_log_file_name(&binary_identifier(), std::process::id());
        if let Err(error) = append_skip_entry(&log_dir, &file_name, &entry) {
            panic!("failed to record test skip for `{test_id}`: {error}");
        }
    } else {
        eprintln!("test skipped: {test_id} ({tool}): {reason}");
    }
}

/// Handle a missing required tool, failing in strict mode or recording a skip.
pub(crate) fn handle_required_tool_skip(test_id: String, tool: &str, reason: &str) {
    if require_test_tools() {
        panic!("required test tool `{tool}` is not available for `{test_id}`: {reason}");
    }
    record_skip(test_id, tool, reason);
}

#[doc(hidden)]
#[macro_export]
macro_rules! skip_test_if_missing_tools {
    ($test_name:ident, [$($tool:expr),+], $reason:expr) => {{
        let tools = [$($tool),+];
        if let Some(missing) = $crate::test_support::first_missing_tool(&tools) {
            $crate::test_support::handle_required_tool_skip(
                $crate::test_support::canonical_test_id(
                    file!(),
                    module_path!(),
                    stringify!($test_name),
                ),
                missing,
                $reason,
            );
            return;
        }
    }};
}

#[doc(hidden)]
#[macro_export]
macro_rules! skip_test_if_missing_tool {
    ($test_name:ident, $tool:expr, $reason:expr) => {{
        if !$crate::test_support::tool_available($tool) {
            $crate::test_support::handle_required_tool_skip(
                $crate::test_support::canonical_test_id(
                    file!(),
                    module_path!(),
                    stringify!($test_name),
                ),
                $tool,
                $reason,
            );
            return;
        }
    }};
}

#[doc(hidden)]
#[macro_export]
macro_rules! record_optional_test_skip {
    ($test_name:ident, $tool:expr, $reason:expr) => {{
        $crate::test_support::record_skip(
            $crate::test_support::canonical_test_id(
                file!(),
                module_path!(),
                stringify!($test_name),
            ),
            $tool,
            $reason,
        );
    }};
}

#[doc(hidden)]
#[macro_export]
macro_rules! skip_optional_test {
    ($test_name:ident, $tool:expr, $reason:expr) => {{
        $crate::record_optional_test_skip!($test_name, $tool, $reason);
        return;
    }};
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::TempWorkDir;
    use std::process::Output;

    const CHILD_MODE_ENV: &str = "ATHANSCRIBE_TEST_SUPPORT_CHILD_MODE";
    const CHILD_TEST_NAME: &str = "test_support::tests::child_helper";
    const SLEEPER_ENV: &str = "ATHANSCRIBE_TEST_SUPPORT_SLEEPER";

    fn child_command(mode: &str) -> Command {
        let exe = std::env::current_exe().expect("test binary");
        let mut command = Command::new(exe);
        command
            .arg("--exact")
            .arg(CHILD_TEST_NAME)
            .arg("--nocapture")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env(CHILD_MODE_ENV, mode)
            .env_remove(SKIP_LOG_ENV)
            .env_remove(REQUIRE_TEST_TOOLS_ENV);
        command
    }

    fn run_child(mode: &str, configure: impl FnOnce(&mut Command)) -> Output {
        let mut command = child_command(mode);
        configure(&mut command);
        command.output().expect("run child test")
    }

    fn combined_output(output: &Output) -> String {
        format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    }

    fn log_entries(log_dir: &Path) -> Vec<(PathBuf, Vec<serde_json::Value>)> {
        let mut files: Vec<PathBuf> = fs::read_dir(log_dir)
            .expect("read log dir")
            .map(|entry| entry.expect("dir entry").path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
            .collect();
        files.sort();
        files
            .into_iter()
            .map(|path| {
                let content = fs::read_to_string(&path).expect("read log file");
                let entries = content
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .map(|line| serde_json::from_str(line).expect("valid JSON line"))
                    .collect();
                (path, entries)
            })
            .collect()
    }

    fn child_test_id() -> String {
        canonical_test_id(
            file!(),
            module_path!(),
            "child_helper",
        )
    }

    /// Child helper that stays alive until the parent kills it.
    #[test]
    fn child_sleeper() {
        if std::env::var_os(SLEEPER_ENV).is_none() {
            return;
        }
        std::thread::sleep(Duration::from_secs(30));
    }

    /// Child helper invoked in a subprocess by the tests below.
    #[test]
    fn child_helper() {
        let Ok(mode) = std::env::var(CHILD_MODE_ENV) else {
            return;
        };
        match mode.as_str() {
            "optional" => {
                crate::record_optional_test_skip!(
                    child_helper,
                    "symlink",
                    "child optional skip"
                );
            }
            "optional-twice" => {
                crate::record_optional_test_skip!(
                    child_helper,
                    "symlink",
                    "child append first"
                );
                crate::record_optional_test_skip!(
                    child_helper,
                    "symlink",
                    "child append second"
                );
            }
            "optional-require" => {
                crate::record_optional_test_skip!(
                    child_helper,
                    "onnx-model",
                    "optional skip under require tools"
                );
            }
            "required-missing" | "required-missing-require" => {
                crate::skip_test_if_missing_tool!(
                    child_helper,
                    "definitely-missing-test-tool-xyz",
                    "missing required tool for child test"
                );
            }
            "unset" => {
                crate::record_optional_test_skip!(child_helper, "symlink", "unset log directory");
            }
            "write-failure" => {
                crate::record_optional_test_skip!(
                    child_helper,
                    "symlink",
                    "write failure test"
                );
            }
            other => panic!("unknown child mode `{other}`"),
        }
    }

    #[test]
    fn canonical_identity_is_repository_relative_and_stable() {
        let id = canonical_test_id(
            file!(),
            module_path!(),
            "canonical_identity_is_repository_relative_and_stable",
        );
        assert!(
            id.starts_with("crates/athanscribe-core/src/test_support.rs::"),
            "unexpected canonical id: {id}"
        );
        assert!(id.contains("::athanscribe_core::test_support::tests::"));
        assert!(id.ends_with("::canonical_identity_is_repository_relative_and_stable"));
        assert!(!id.contains('\\'));
        assert!(!id.starts_with('/'));
        assert!(!id.contains(":/"));
        assert!(!id.contains(".."));
    }

    #[test]
    fn source_paths_normalize_separators_roots_and_relative_forms() {
        let repo = Path::new("/workspace");
        let crate_dir = Path::new("/workspace/crates/athanscribe-core");
        let expected = "crates/athanscribe-core/src/pipeline.rs";
        for input in [
            "crates/athanscribe-core/src/pipeline.rs",
            "crates\\athanscribe-core\\src\\pipeline.rs",
            "./crates/athanscribe-core/src/pipeline.rs",
            "/workspace/crates/athanscribe-core/src/pipeline.rs",
            "src/pipeline.rs",
            ".\\src\\pipeline.rs",
        ] {
            assert_eq!(
                normalize_source_path(input, repo, crate_dir),
                expected,
                "input {input}"
            );
        }

        let windows_repo = Path::new(r"C:\workspace");
        let windows_crate = Path::new(r"C:\workspace\crates\athanscribe-core");
        for input in [
            r"C:\workspace\crates\athanscribe-core\src\pipeline.rs",
            r"crates\athanscribe-core\src\pipeline.rs",
            r"src\pipeline.rs",
        ] {
            assert_eq!(
                normalize_source_path(input, windows_repo, windows_crate),
                expected,
                "windows input {input}"
            );
        }

        assert_eq!(
            canonical_test_id_with_roots(
                r"src\pipeline.rs",
                "athanscribe_core::pipeline::tests",
                "pipeline_runs",
                windows_repo,
                windows_crate,
            ),
            "crates/athanscribe-core/src/pipeline.rs::athanscribe_core::pipeline::tests::pipeline_runs"
        );
    }

    #[test]
    fn platform_and_binary_file_names_are_normalized() {
        let expected = if cfg!(target_os = "macos") {
            "macos"
        } else if cfg!(target_os = "windows") {
            "windows"
        } else {
            "linux"
        };
        assert_eq!(platform_name(), expected);
        assert_eq!(
            skip_log_file_name("crate/test:binary", 4242),
            "crate_test_binary-4242.jsonl"
        );
        assert_eq!(skip_log_file_name("", 1), "test-binary-1.jsonl");
        assert_ne!(
            skip_log_file_name("crate-a", 1),
            skip_log_file_name("crate-b", 1)
        );
        assert_ne!(
            skip_log_file_name("crate-a", 1),
            skip_log_file_name("crate-a", 2)
        );
    }

    #[test]
    fn missing_tool_detection_reports_the_missing_tool() {
        let missing = "definitely-missing-test-tool-xyz";
        assert!(!tool_available(missing));
        assert_eq!(first_missing_tool(&[missing]), Some(missing));
        assert_eq!(first_missing_tool(&[]), None);
    }

    #[test]
    fn append_skip_entry_reports_unwritable_directory_with_path_and_error() {
        let work = TempWorkDir::new("athanscribe-skip-write-error").expect("temp dir");
        let occupied = work.path().join("not-a-directory");
        fs::write(&occupied, b"file").expect("write blocker file");
        let entry = SkipLogEntry {
            test_id: "crates/example.rs::m::t".to_string(),
            platform: platform_name().to_string(),
            tool: "symlink".to_string(),
            reason: "test".to_string(),
        };
        let error = append_skip_entry(&occupied, "binary-1.jsonl", &entry)
            .expect_err("directory creation must fail");
        let message = error.to_string();
        assert!(
            message.contains(&occupied.display().to_string()),
            "message must name path: {message}"
        );
        assert!(message.contains("failed to create skip log directory"));
    }

    #[test]
    fn append_skip_entry_reports_open_failure_with_path_and_error() {
        let work = TempWorkDir::new("athanscribe-skip-open-error").expect("temp dir");
        let log_dir = work.path().join("logs");
        let file_name = "blocked-1.jsonl";
        fs::create_dir_all(log_dir.join(file_name)).expect("blocking directory");
        let entry = SkipLogEntry {
            test_id: "crates/example.rs::m::t".to_string(),
            platform: platform_name().to_string(),
            tool: "symlink".to_string(),
            reason: "test".to_string(),
        };
        let error = append_skip_entry(&log_dir, file_name, &entry)
            .expect_err("opening a directory as a file must fail");
        let message = error.to_string();
        assert!(
            message.contains(&log_dir.join(file_name).display().to_string()),
            "message must name path: {message}"
        );
        assert!(message.contains("failed to open skip log file"));
    }

    #[test]
    fn write_and_flush_failures_report_path_and_os_error() {
        struct FailingWriter {
            fail_write: bool,
            fail_flush: bool,
        }
        impl Write for FailingWriter {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                if self.fail_write {
                    Err(io::Error::other("disk full"))
                } else {
                    Ok(buf.len())
                }
            }

            fn flush(&mut self) -> io::Result<()> {
                if self.fail_flush {
                    Err(io::Error::other("flush failed"))
                } else {
                    Ok(())
                }
            }
        }

        let path = Path::new("logs").join("binary-1.jsonl");
        let mut write_failure = FailingWriter {
            fail_write: true,
            fail_flush: false,
        };
        let error = write_entry_line(&mut write_failure, &path, "{}")
            .expect_err("write error must be reported");
        let message = error.to_string();
        assert!(message.contains("failed to write skip log file"));
        assert!(message.contains(&path.display().to_string()));
        assert!(message.contains("disk full"));

        let mut flush_failure = FailingWriter {
            fail_write: false,
            fail_flush: true,
        };
        let error = write_entry_line(&mut flush_failure, &path, "{}")
            .expect_err("flush error must be reported");
        let message = error.to_string();
        assert!(message.contains("failed to flush skip log file"));
        assert!(message.contains(&path.display().to_string()));
        assert!(message.contains("flush failed"));
    }

    #[test]
    fn child_process_records_structured_optional_skip_entry() {
        let work = TempWorkDir::new("athanscribe-skip-optional").expect("temp dir");
        let log_dir = work.path().join("logs");
        let output = run_child("optional", |command| {
            command.env(SKIP_LOG_ENV, &log_dir);
        });
        assert!(
            output.status.success(),
            "child failed: {}",
            combined_output(&output)
        );

        let files = log_entries(&log_dir);
        assert_eq!(files.len(), 1, "one per-binary log file expected");
        let (path, entries) = &files[0];
        assert_eq!(entries.len(), 1);
        let entry = entries[0].as_object().expect("entry object");
        assert_eq!(entry.len(), 4, "exact fields required");
        assert_eq!(
            entry.get("test_id").and_then(|value| value.as_str()),
            Some(child_test_id().as_str())
        );
        assert_eq!(
            entry.get("platform").and_then(|value| value.as_str()),
            Some(platform_name())
        );
        assert_eq!(
            entry.get("tool").and_then(|value| value.as_str()),
            Some("symlink")
        );
        assert_eq!(
            entry.get("reason").and_then(|value| value.as_str()),
            Some("child optional skip")
        );
        assert!(path
            .file_name()
            .expect("file name")
            .to_string_lossy()
            .ends_with(".jsonl"));
    }

    #[test]
    fn child_process_creates_directory_and_appends_complete_lines() {
        let work = TempWorkDir::new("athanscribe-skip-append").expect("temp dir");
        let log_dir = work.path().join("nested").join("logs");
        let output = run_child("optional-twice", |command| {
            command.env(SKIP_LOG_ENV, &log_dir);
        });
        assert!(
            output.status.success(),
            "child failed: {}",
            combined_output(&output)
        );
        let files = log_entries(&log_dir);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].1.len(), 2, "both entries appended in one file");
        let reasons: Vec<&str> = files[0]
            .1
            .iter()
            .map(|entry| entry["reason"].as_str().expect("reason"))
            .collect();
        assert_eq!(reasons, vec!["child append first", "child append second"]);
    }

    #[test]
    fn concurrent_child_processes_write_separate_complete_files() {
        let work = TempWorkDir::new("athanscribe-skip-concurrent").expect("temp dir");
        let log_dir = work.path().join("logs");
        let mut first = child_command("optional");
        first.env(SKIP_LOG_ENV, &log_dir);
        let mut second = child_command("optional");
        second.env(SKIP_LOG_ENV, &log_dir);
        let first = first.spawn().expect("spawn first child");
        let second = second.spawn().expect("spawn second child");
        let first = first.wait_with_output().expect("wait first child");
        let second = second.wait_with_output().expect("wait second child");
        assert!(first.status.success(), "{}", combined_output(&first));
        assert!(second.status.success(), "{}", combined_output(&second));

        let files = log_entries(&log_dir);
        assert_eq!(files.len(), 2, "each process must own its own file");
        assert_ne!(files[0].0, files[1].0);
        for (_, entries) in &files {
            assert_eq!(entries.len(), 1);
            assert_eq!(
                entries[0]["test_id"].as_str(),
                Some(child_test_id().as_str())
            );
        }
    }

    #[test]
    fn unset_log_env_writes_no_files_and_still_skips() {
        let work = TempWorkDir::new("athanscribe-skip-unset").expect("temp dir");
        let output = run_child("unset", |command| {
            command.current_dir(work.path());
        });
        assert!(
            output.status.success(),
            "child failed: {}",
            combined_output(&output)
        );
        assert!(
            fs::read_dir(work.path()).expect("read temp dir").next().is_none(),
            "unset log env must not create files"
        );
        assert!(combined_output(&output).contains("test skipped"));
    }

    #[test]
    fn missing_required_tool_logs_structured_skip_outside_strict_mode() {
        let work = TempWorkDir::new("athanscribe-skip-missing-tool").expect("temp dir");
        let log_dir = work.path().join("logs");
        let output = run_child("required-missing", |command| {
            command.env(SKIP_LOG_ENV, &log_dir);
        });
        assert!(
            output.status.success(),
            "missing tool should skip when strict mode is off: {}",
            combined_output(&output)
        );
        let files = log_entries(&log_dir);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].1.len(), 1);
        assert_eq!(
            files[0].1[0]["tool"].as_str(),
            Some("definitely-missing-test-tool-xyz")
        );
        assert_eq!(
            files[0].1[0]["reason"].as_str(),
            Some("missing required tool for child test")
        );
    }

    #[test]
    fn strict_require_tools_mode_fails_with_tool_and_test_id() {
        let work = TempWorkDir::new("athanscribe-skip-strict-failure").expect("temp dir");
        let log_dir = work.path().join("logs");
        let output = run_child("required-missing-require", |command| {
            command
                .env(SKIP_LOG_ENV, &log_dir)
                .env(REQUIRE_TEST_TOOLS_ENV, "1");
        });
        assert!(
            !output.status.success(),
            "strict mode must fail missing required tools"
        );
        let text = combined_output(&output);
        assert!(text.contains("required test tool `definitely-missing-test-tool-xyz`"));
        assert!(text.contains(&child_test_id()));
        assert!(
            !log_dir.exists(),
            "strict failure must not record a skip entry"
        );
    }

    #[test]
    fn optional_skip_still_logs_under_strict_require_tools_mode() {
        let work = TempWorkDir::new("athanscribe-skip-optional-strict").expect("temp dir");
        let log_dir = work.path().join("logs");
        let output = run_child("optional-require", |command| {
            command
                .env(SKIP_LOG_ENV, &log_dir)
                .env(REQUIRE_TEST_TOOLS_ENV, "1");
        });
        assert!(
            output.status.success(),
            "optional skip must not fail strict mode: {}",
            combined_output(&output)
        );
        let files = log_entries(&log_dir);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].1.len(), 1);
        assert_eq!(
            files[0].1[0]["tool"].as_str(),
            Some("onnx-model")
        );
    }

    #[test]
    fn write_failure_fails_the_test_loudly_with_path_and_error() {
        let work = TempWorkDir::new("athanscribe-skip-write-failure-child").expect("temp dir");
        let blocker = work.path().join("log-file-blocker");
        fs::write(&blocker, b"not a directory").expect("write blocker");
        let output = run_child("write-failure", |command| {
            command.env(SKIP_LOG_ENV, &blocker);
        });
        assert!(!output.status.success(), "write failure must fail the test");
        let text = combined_output(&output);
        assert!(
            text.contains(&blocker.display().to_string()),
            "failure must name path: {text}"
        );
        assert!(text.contains("failed to create skip log directory"));
    }

    #[test]
    fn windows_and_unix_liveness_mapping_covers_every_result() {
        const ERROR_ACCESS_DENIED: u32 = 5;
        const ERROR_INVALID_PARAMETER: u32 = 87;
        const STILL_ACTIVE: u32 = 259;

        assert_eq!(
            classify_windows_open_failure(ERROR_INVALID_PARAMETER, ERROR_INVALID_PARAMETER),
            ProcessLiveness::Terminated
        );
        assert_eq!(
            classify_windows_open_failure(ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER),
            ProcessLiveness::Unknown
        );
        assert_eq!(
            classify_windows_open_failure(1234, ERROR_INVALID_PARAMETER),
            ProcessLiveness::Unknown
        );
        assert_eq!(
            classify_windows_exit_query(false, STILL_ACTIVE, STILL_ACTIVE),
            ProcessLiveness::Unknown
        );
        assert_eq!(
            classify_windows_exit_query(true, STILL_ACTIVE, STILL_ACTIVE),
            ProcessLiveness::Alive
        );
        assert_eq!(
            classify_windows_exit_query(true, 0, STILL_ACTIVE),
            ProcessLiveness::Terminated
        );
        assert_eq!(
            classify_windows_exit_query(true, 42, STILL_ACTIVE),
            ProcessLiveness::Terminated
        );

        const ESRCH: i32 = 3;
        assert_eq!(
            classify_unix_kill_result(true, None, ESRCH),
            ProcessLiveness::Alive
        );
        assert_eq!(
            classify_unix_kill_result(false, Some(ESRCH), ESRCH),
            ProcessLiveness::Terminated
        );
        assert_eq!(
            classify_unix_kill_result(false, Some(1), ESRCH),
            ProcessLiveness::Unknown
        );
        assert_eq!(
            classify_unix_kill_result(false, Some(13), ESRCH),
            ProcessLiveness::Unknown
        );
        assert_eq!(
            classify_unix_kill_result(false, Some(99), ESRCH),
            ProcessLiveness::Unknown
        );
        assert_eq!(
            classify_unix_kill_result(false, None, ESRCH),
            ProcessLiveness::Unknown
        );
    }

    #[test]
    fn wait_for_process_status_polls_to_confirmed_termination_or_returns_last_unknown() {
        let mut statuses = [ProcessLiveness::Unknown, ProcessLiveness::Alive].into_iter();
        let mut calls = 0;
        let status = wait_for_process_status(
            || {
                calls += 1;
                statuses.next().unwrap_or(ProcessLiveness::Terminated)
            },
            Duration::from_millis(200),
            Duration::from_millis(1),
        );
        assert_eq!(status, ProcessLiveness::Terminated);
        assert_eq!(calls, 3);

        let mut unknown_calls = 0;
        let status = wait_for_process_status(
            || {
                unknown_calls += 1;
                ProcessLiveness::Unknown
            },
            Duration::from_millis(20),
            Duration::from_millis(1),
        );
        assert_eq!(status, ProcessLiveness::Unknown);
        assert!(unknown_calls >= 2);
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn current_process_reports_alive() {
        assert_process_alive(std::process::id(), "current test process");
    }

    #[test]
    fn spawned_child_reports_alive_then_confirmed_terminated() {
        let exe = std::env::current_exe().expect("test binary");
        let mut command = Command::new(exe);
        command
            .arg("--exact")
            .arg("test_support::tests::child_sleeper")
            .arg("--nocapture")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env(SLEEPER_ENV, "1")
            .env_remove(SKIP_LOG_ENV)
            .env_remove(REQUIRE_TEST_TOOLS_ENV);
        let mut child = command.spawn().expect("spawn sleeper child");
        let pid = child.id();
        assert_process_alive(pid, "spawned sleeper");
        assert_eq!(
            wait_for_process_termination(pid, Duration::from_millis(40)),
            ProcessLiveness::Alive,
            "running child must not be reported terminated"
        );

        child.kill().expect("kill sleeper child");
        child.wait().expect("reap sleeper child");
        assert_process_terminated(pid, "killed sleeper child");
    }

    #[cfg(windows)]
    #[test]
    fn windows_handle_guard_closes_handle_on_drop_and_panic() {
        use windows_sys::Win32::Foundation::{GetHandleInformation, HANDLE};
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };

        fn open_self() -> HANDLE {
            // SAFETY: querying the current process metadata.
            unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, std::process::id()) }
        }

        fn handle_is_valid(handle: HANDLE) -> bool {
            let mut flags = 0u32;
            // SAFETY: `handle` is a valid handle and `flags` is writable.
            unsafe { GetHandleInformation(handle, &mut flags) != 0 }
        }

        let handle = open_self();
        assert!(!handle.is_null());
        {
            let guard = HandleGuard::new(handle);
            assert!(handle_is_valid(guard.0));
        }
        assert!(!handle_is_valid(handle), "drop must close the process handle");

        let panic_handle = open_self();
        assert!(!panic_handle.is_null());
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = HandleGuard::new(panic_handle);
            panic!("simulated panic while holding handle");
        }));
        assert!(result.is_err());
        assert!(
            !handle_is_valid(panic_handle),
            "unwinding panic must close the process handle"
        );
    }
}
