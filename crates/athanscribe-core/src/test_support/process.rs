//! Tri-state process liveness test helpers.

use std::time::{Duration, Instant};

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
unsafe extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

#[cfg(unix)]
fn unix_process_liveness(pid: u32) -> ProcessLiveness {
    // POSIX ESRCH: no process with the given pid.
    const ESRCH: i32 = 3;
    // SAFETY: kill with signal 0 only checks process existence/permissions.
    let result = unsafe { kill(pid as i32, 0) };
    if result == 0 {
        classify_unix_kill_result(true, None, ESRCH)
    } else {
        let error = std::io::Error::last_os_error().raw_os_error();
        classify_unix_kill_result(false, error, ESRCH)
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


#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::skip_log::{REQUIRE_TEST_TOOLS_ENV, SKIP_LOG_ENV};
    use std::process::{Command, Stdio};
    use std::time::Duration;

    const SLEEPER_ENV: &str = "ATHANSCRIBE_TEST_SUPPORT_SLEEPER";

    /// Child helper that stays alive until the parent kills it.
    #[test]
    fn child_sleeper() {
        if std::env::var_os(SLEEPER_ENV).is_none() {
            return;
        }
        std::thread::sleep(Duration::from_secs(30));
    }

    /// Child helper that exits normally as soon as it runs.
    #[test]
    fn child_exiter() {}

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
            .arg("test_support::process::tests::child_sleeper")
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

    #[test]
    fn naturally_exited_child_is_confirmed_terminated_after_wait() {
        let exe = std::env::current_exe().expect("test binary");
        let mut command = Command::new(exe);
        command
            .arg("--exact")
            .arg("test_support::process::tests::child_exiter")
            .arg("--nocapture")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env_remove(SKIP_LOG_ENV)
            .env_remove(REQUIRE_TEST_TOOLS_ENV);
        let mut child = command.spawn().expect("spawn exiting child");
        let pid = child.id();
        let status = child.wait().expect("wait exiting child");
        assert!(status.success(), "exiting child test must succeed");
        assert_process_terminated(pid, "naturally exited child");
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
