//! The `verimap-gateway` command.

use std::ffi::OsString;
use std::future::Future;
use std::process::ExitCode;

use tokio::net::TcpListener;
use verimap_protocol::gateway::hash_hex;

use crate::config::{Config, ConfigError, USAGE};
use crate::core::Core;
use crate::server::{Gateway, serve};

/// Completes on Ctrl-C (SIGINT).
pub fn ctrl_c() -> impl Future<Output = ()> {
    futures_util::FutureExt::map(tokio::signal::ctrl_c(), drop)
}

/// A fresh 256-bit session token as 64 hex digits, from the OS generator.
pub fn new_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| format!("no secure random source: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Parses `args`, opens the journal, and serves until `shutdown`.
/// Exit codes: 0 after shutdown or `--help`, 2 for bad arguments, 1 for a
/// startup or server failure.
pub fn main_with(
    args: impl IntoIterator<Item = OsString>,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> ExitCode {
    let config = match Config::parse(args) {
        Ok(config) => config,
        Err(ConfigError::Help) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(ConfigError::Usage(message)) => {
            eprintln!("verimap-gateway: {message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(config, shutdown) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("verimap-gateway: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(
    config: Config,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), Box<dyn std::error::Error>> {
    let site = verimap_sim::demo_site().map_err(|e| format!("demo site: {e}"))?;
    let core = Core::open(&config.db, &site, config.limits.journal_events)
        .map_err(|e| format!("{}: {e}", config.db.display()))?;
    let store = core.authority().store();
    println!(
        "verimap-gateway: journal {} at event {} (state hash {}, replay verified)",
        config.db.display(),
        store.last_sequence(),
        hash_hex(store.state_hash())
    );
    let token = new_token()?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let listener = TcpListener::bind(config.bind)
            .await
            .map_err(|e| format!("cannot listen on {}: {e}", config.bind))?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        println!("verimap-gateway: listening on http://{addr}");
        println!(
            "verimap-gateway: allowed browser origins: {}",
            config.allowed_origins.join(", ")
        );
        // The only time the token is written anywhere.
        println!("verimap-gateway: session token (shown once): {token}");
        let gw = Gateway::new(core, token, &config);
        serve(listener, gw, shutdown).await?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::tests::temp_db;

    fn code(c: ExitCode) -> String {
        format!("{c:?}")
    }

    fn args(a: &[&str]) -> Vec<OsString> {
        a.iter().map(OsString::from).collect()
    }

    #[test]
    fn help_usage_and_startup_failures_have_exit_codes() {
        assert_eq!(
            code(main_with(args(&["--help"]), async {})),
            code(ExitCode::SUCCESS)
        );
        assert_eq!(
            code(main_with(args(&[]), async {})),
            code(ExitCode::from(2))
        );
        let missing = [
            "--db",
            "/nonexistent-dir/x/j.sqlite",
            "--bind",
            "127.0.0.1:0",
        ];
        assert_eq!(
            code(main_with(args(&missing), async {})),
            code(ExitCode::FAILURE)
        );
    }

    #[test]
    fn serves_on_loopback_until_shutdown() {
        let db = temp_db("cli").display().to_string();
        let ok = ["--db", db.as_str(), "--bind", "127.0.0.1:0"];
        assert_eq!(
            code(main_with(args(&ok), async {})),
            code(ExitCode::SUCCESS)
        );
        // Reopening the same journal works after a shutdown.
        assert_eq!(
            code(main_with(args(&ok), async {})),
            code(ExitCode::SUCCESS)
        );
        // A port in use is a startup failure.
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = taken.local_addr().unwrap().to_string();
        let busy = ["--db", db.as_str(), "--bind", port.as_str()];
        assert_eq!(
            code(main_with(args(&busy), async {})),
            code(ExitCode::FAILURE)
        );
    }

    #[test]
    fn tokens_are_fresh_256_bit_hex() {
        let a = new_token().unwrap();
        let b = new_token().unwrap();
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[tokio::test]
    async fn ctrl_c_waits_for_a_signal() {
        let waited = tokio::time::timeout(std::time::Duration::from_millis(20), ctrl_c()).await;
        assert!(waited.is_err());
    }
}
