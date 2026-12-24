//! `verimap-testroom`: see `verimap-testroom --help` and the crate's README.

use std::process::ExitCode;

fn main() -> ExitCode {
    verimap_testroom::cli::main_with(std::env::args_os().skip(1))
}

#[cfg(test)]
mod tests {
    /// The test harness names no output folder, so this is a usage error and
    /// nothing is written.
    #[test]
    fn main_without_a_folder_is_a_usage_error() {
        assert_eq!(
            format!("{:?}", super::main()),
            format!("{:?}", std::process::ExitCode::from(2))
        );
    }
}
