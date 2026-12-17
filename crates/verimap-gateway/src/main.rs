//! `verimap-gateway`: see `verimap-gateway --help` and docs/gateway.md.

use std::process::ExitCode;

fn main() -> ExitCode {
    verimap_gateway::cli::main_with(std::env::args_os().skip(1), verimap_gateway::cli::ctrl_c())
}

#[cfg(test)]
mod tests {
    /// The test harness passes no `--db`, so this is a usage error and
    /// returns at once instead of serving.
    #[test]
    fn main_without_a_journal_is_a_usage_error() {
        assert_eq!(
            format!("{:?}", super::main()),
            format!("{:?}", std::process::ExitCode::from(2))
        );
    }
}
