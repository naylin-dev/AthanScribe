//! Canonical repository-relative test identities.

use std::path::Path;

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


#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn canonical_identity_is_repository_relative_and_stable() {
        let id = canonical_test_id(
            file!(),
            module_path!(),
            "canonical_identity_is_repository_relative_and_stable",
        );
        assert!(
            id.starts_with("crates/athanscribe-core/src/test_support/identity.rs::"),
            "unexpected canonical id: {id}"
        );
        assert!(id.contains("::athanscribe_core::test_support::identity::tests::"));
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
}
