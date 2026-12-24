//! `verimap-scan-build`: see `verimap-scan-build --help` and the crate's README.

use std::process::ExitCode;

fn main() -> ExitCode {
    verimap_scan_build::cli::main_with(std::env::args_os().skip(1))
}

#[cfg(test)]
mod tests {
    /// The test harness names no recording, so this is a usage error and
    /// nothing is started.
    #[test]
    fn main_without_a_recording_is_a_usage_error() {
        assert_eq!(
            format!("{:?}", super::main()),
            format!("{:?}", std::process::ExitCode::from(2))
        );
    }
}
