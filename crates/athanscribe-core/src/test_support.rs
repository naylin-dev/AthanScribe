//! Test-only support for structured skip reporting, canonical test ids, and
//! process liveness.

mod identity;
mod process;
mod skip_log;

pub(crate) use identity::canonical_test_id;
#[cfg(unix)]
pub(crate) use process::assert_process_alive;
pub(crate) use process::assert_process_terminated;
pub(crate) use skip_log::{
    first_missing_tool, handle_required_tool_skip, record_skip, tool_available,
};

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

