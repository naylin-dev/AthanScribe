//! Availability checks for optional model backend executables.
//!
//! `whisper-cli` (whisper.cpp GGUF models) and `llama-server` (Qwen3-ASR
//! llama.cpp models) are only needed by the models that use them, so their
//! presence is reported per backend and surfaced contextually in the UI. The
//! check never executes the tools.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::asr::LLAMA_SERVER_ENV;
use crate::audio::{find_tool_in, is_executable_file, tool_search_dirs};

/// Environment variable overriding the `whisper-cli` executable path.
pub const WHISPER_CLI_ENV: &str = "ATHANSCRIBE_WHISPER_CLI";

/// Whether the optional backend tools are available on this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendTools {
    /// `whisper-cli` from whisper.cpp (needed by `gguf` models).
    pub whisper_cli: bool,
    /// `llama-server` from llama.cpp (needed by `qwen3_asr` models).
    pub llama_server: bool,
}

/// Check `whisper-cli` and `llama-server` on `PATH` (plus the platform tool
/// directories) or via `ATHANSCRIBE_WHISPER_CLI` / `ATHANSCRIBE_LLAMA_SERVER`.
pub fn detect_backend_tools() -> BackendTools {
    let dirs = tool_search_dirs();
    detect_backend_tools_in(
        &dirs,
        std::env::var(WHISPER_CLI_ENV).ok().as_deref(),
        std::env::var(LLAMA_SERVER_ENV).ok().as_deref(),
    )
}

/// Availability check against an explicit search path and override values.
///
/// An override may be a path to the executable or a bare command name looked
/// up in `search_dirs`; when it is missing or blank the tool name on
/// `search_dirs` is used instead. Nothing is executed.
pub fn detect_backend_tools_in(
    search_dirs: &[PathBuf],
    whisper_override: Option<&str>,
    llama_override: Option<&str>,
) -> BackendTools {
    BackendTools {
        whisper_cli: tool_available(whisper_override, "whisper-cli", search_dirs),
        llama_server: tool_available(llama_override, "llama-server", search_dirs),
    }
}

fn tool_available(override_value: Option<&str>, tool: &str, search_dirs: &[PathBuf]) -> bool {
    let Some(value) = override_value
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return find_tool_in(tool, search_dirs).is_some();
    };
    if value.contains('/') || value.contains('\\') || Path::new(value).is_absolute() {
        is_executable_file(Path::new(value))
    } else {
        find_tool_in(value, search_dirs).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::TempWorkDir;

    fn write_tool(dir: &Path, name: &str, executable: bool) -> PathBuf {
        std::fs::create_dir_all(dir).expect("tool dir");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.join(name);
            std::fs::write(&path, b"#!/bin/sh\nexit 0\n").expect("write tool stub");
            let mode = if executable { 0o755 } else { 0o644 };
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode))
                .expect("chmod tool stub");
            path
        }
        #[cfg(not(unix))]
        {
            let _ = executable;
            let path = dir.join(format!("{name}.exe"));
            std::fs::write(&path, b"stub").expect("write tool stub");
            path
        }
    }

    #[test]
    fn detects_tools_on_the_search_path_without_executing_them() {
        let work = TempWorkDir::new("athanscribe-backend-tools").expect("temp dir");
        let empty = detect_backend_tools_in(&[work.path().join("empty")], None, None);
        assert!(!empty.whisper_cli);
        assert!(!empty.llama_server);

        let bin = work.path().join("bin");
        write_tool(&bin, "whisper-cli", true);
        let only_whisper = detect_backend_tools_in(std::slice::from_ref(&bin), None, None);
        assert!(only_whisper.whisper_cli);
        assert!(!only_whisper.llama_server);

        write_tool(&bin, "llama-server", true);
        let both = detect_backend_tools_in(std::slice::from_ref(&bin), None, None);
        assert!(both.whisper_cli);
        assert!(both.llama_server);

        #[cfg(unix)]
        {
            let non_exec = work.path().join("non-exec");
            write_tool(&non_exec, "whisper-cli", false);
            let tools = detect_backend_tools_in(std::slice::from_ref(&non_exec), None, None);
            assert!(!tools.whisper_cli, "non-executable file does not count");
        }
    }

    #[test]
    fn env_overrides_select_custom_paths_and_bare_names() {
        let work = TempWorkDir::new("athanscribe-backend-tools-env").expect("temp dir");
        let custom = work.path().join("custom");
        let whisper = write_tool(&custom, "my-whisper", true);
        let llama = write_tool(&custom, "my-llama", true);
        let whisper_override = whisper.to_string_lossy().to_string();
        let llama_override = llama.to_string_lossy().to_string();

        let tools = detect_backend_tools_in(
            &[work.path().join("empty")],
            Some(&whisper_override),
            Some(&llama_override),
        );
        assert!(tools.whisper_cli);
        assert!(tools.llama_server);

        write_tool(&custom, "llama-server", true);
        // A bad override reports the tool missing instead of silently falling back.
        let bad = detect_backend_tools_in(
            std::slice::from_ref(&custom),
            Some("/definitely/missing/whisper-cli"),
            Some("   "),
        );
        assert!(!bad.whisper_cli);
        assert!(
            bad.llama_server,
            "blank override falls back to PATH lookup for llama-server"
        );

        // Bare override names are resolved on the search path.
        let bare = detect_backend_tools_in(
            std::slice::from_ref(&custom),
            Some("my-whisper"),
            Some("missing-llama"),
        );
        assert!(bare.whisper_cli);
        assert!(!bare.llama_server);
    }

    struct EnvGuard {
        key: &'static str,
        previous: Option<String>,
    }

    impl EnvGuard {
        fn set(key: &'static str, value: &str) -> Self {
            let previous = std::env::var(key).ok();
            // SAFETY: only this test mutates the backend tool env vars; it restores them on drop.
            unsafe {
                std::env::set_var(key, value);
            }
            Self { key, previous }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            // SAFETY: restores the value saved in `set`.
            unsafe {
                match &self.previous {
                    Some(value) => std::env::set_var(self.key, value),
                    None => std::env::remove_var(self.key),
                }
            }
        }
    }

    #[test]
    fn detect_reads_overrides_from_environment() {
        let work = TempWorkDir::new("athanscribe-backend-tools-runtime").expect("temp dir");
        let whisper = write_tool(work.path(), "custom-whisper", true);
        let llama = write_tool(work.path(), "custom-llama", true);
        let _whisper_guard = EnvGuard::set(WHISPER_CLI_ENV, &whisper.to_string_lossy());
        let _llama_guard = EnvGuard::set(LLAMA_SERVER_ENV, &llama.to_string_lossy());
        let tools = detect_backend_tools();
        assert!(tools.whisper_cli);
        assert!(tools.llama_server);
    }
}
