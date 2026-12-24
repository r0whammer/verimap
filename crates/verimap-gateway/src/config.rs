//! Command-line configuration and its network exposure rules.

use std::ffi::OsString;
use std::net::SocketAddr;
use std::path::PathBuf;

/// Loopback address and port used when `--bind` is absent.
pub const DEFAULT_BIND: &str = "127.0.0.1:8740";

/// Browser origins allowed by default on loopback: the development server of
/// the old Map app, which is gone.
pub const DEFAULT_ORIGINS: [&str; 2] = ["http://127.0.0.1:5173", "http://localhost:5173"];

/// Most `--allow-origin` values.
pub const MAX_ORIGINS: usize = 16;

/// Longest accepted origin, in bytes.
pub const MAX_ORIGIN_BYTES: usize = 255;

/// Usage text for `--help` and argument errors.
pub const USAGE: &str =
    "usage: verimap-gateway --db <path> [--bind <addr:port>] [--lan --allow-origin <origin>...]

  --db <path>            SQLite journal; created with the demo site if missing
  --bind <addr:port>     listen address (default 127.0.0.1:8740, loopback only)
  --lan                  allow a non-loopback --bind; needs --allow-origin
  --allow-origin <url>   browser origin allowed to connect, e.g. https://host:4173
                         (repeatable, at most 16; default: the local dev server)
  --help                 show this text";

/// Fixed resource bounds. Every queue and request is bounded before
/// allocation or buffering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Committed events the session journal may hold.
    pub journal_events: usize,
    /// Largest request body, in bytes.
    pub max_body_bytes: usize,
    /// Most events in one `/v1/events` page.
    pub page_events: usize,
    /// Most events a new WebSocket subscriber may need to catch up on;
    /// further behind, it must page over HTTP first.
    pub stream_backlog: usize,
    /// Committed events buffered per WebSocket subscriber before it is
    /// dropped and told to resnapshot.
    pub client_queue: usize,
    /// Concurrent WebSocket subscribers.
    pub max_clients: usize,
    /// Longest wait for one WebSocket send before the client is dropped,
    /// in milliseconds.
    pub send_timeout_ms: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            journal_events: verimap_domain::Authority::DEFAULT_JOURNAL_LIMIT,
            max_body_bytes: 64 * 1024,
            page_events: 1000,
            stream_backlog: 10_000,
            client_queue: 1024,
            max_clients: 32,
            send_timeout_ms: 10_000,
        }
    }
}

/// A validated gateway configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// SQLite journal path.
    pub db: PathBuf,
    /// Listen address.
    pub bind: SocketAddr,
    /// Browser origins allowed to call the gateway. Requests without an
    /// `Origin` header (non-browser clients) are not restricted by it.
    pub allowed_origins: Vec<String>,
    /// Resource bounds.
    pub limits: Limits,
}

/// Why arguments were not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    /// `--help` was given.
    Help,
    /// The arguments are wrong; the text says how.
    Usage(String),
}

impl Config {
    /// A loopback configuration with default limits and origins.
    pub fn loopback(db: PathBuf) -> Self {
        Self {
            db,
            bind: SocketAddr::from(([127, 0, 0, 1], 8740)),
            allowed_origins: DEFAULT_ORIGINS.iter().map(|s| (*s).to_owned()).collect(),
            limits: Limits::default(),
        }
    }

    /// Parses arguments (without the program name) and applies the
    /// exposure rules: a non-loopback address needs `--lan` and at least
    /// one explicit `--allow-origin`.
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Self, ConfigError> {
        let mut args = args.into_iter();
        let mut db = None;
        let mut bind = None;
        let mut lan = false;
        let mut origins = Vec::new();
        while let Some(arg) = args.next() {
            let arg = arg
                .into_string()
                .map_err(|_| usage("arguments must be valid UTF-8"))?;
            match arg.as_str() {
                "--help" | "-h" => return Err(ConfigError::Help),
                "--lan" => lan = true,
                "--db" => db = Some(PathBuf::from(value(&mut args, "--db")?)),
                "--bind" => {
                    let text = value(&mut args, "--bind")?;
                    bind = Some(
                        text.parse::<SocketAddr>()
                            .map_err(|_| usage(&format!("--bind {text:?} is not addr:port")))?,
                    );
                }
                "--allow-origin" => {
                    if origins.len() == MAX_ORIGINS {
                        return Err(usage("at most 16 --allow-origin values"));
                    }
                    origins.push(origin(value(&mut args, "--allow-origin")?)?);
                }
                other => return Err(usage(&format!("unexpected argument {other:?}"))),
            }
        }
        let db = db.ok_or_else(|| usage("--db <path> is required"))?;
        let mut config = Self::loopback(db);
        if let Some(bind) = bind {
            config.bind = bind;
        }
        if !config.bind.ip().is_loopback() && !lan {
            return Err(usage(
                "a non-loopback --bind exposes the gateway to the network; add --lan to confirm",
            ));
        }
        if lan && origins.is_empty() {
            return Err(usage("--lan needs at least one --allow-origin"));
        }
        if !origins.is_empty() {
            config.allowed_origins = origins;
        }
        Ok(config)
    }
}

fn usage(message: &str) -> ConfigError {
    ConfigError::Usage(message.to_owned())
}

fn value(args: &mut impl Iterator<Item = OsString>, flag: &str) -> Result<String, ConfigError> {
    args.next()
        .and_then(|v| v.into_string().ok())
        .ok_or_else(|| usage(&format!("{flag} needs a value")))
}

/// Accepts `http(s)://host[:port]` exactly as a browser sends it in the
/// `Origin` header: no path, query, credentials, or wildcard.
fn origin(text: String) -> Result<String, ConfigError> {
    let rest = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"));
    let valid = text.len() <= MAX_ORIGIN_BYTES
        && rest.is_some_and(|host| {
            !host.is_empty()
                && host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-.:[]".contains(&b))
        });
    if !valid {
        return Err(usage(&format!(
            "--allow-origin {text:?} must look like https://host[:port]"
        )));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Config, ConfigError> {
        Config::parse(args.iter().map(OsString::from))
    }

    fn message(args: &[&str]) -> String {
        match parse(args).unwrap_err() {
            ConfigError::Usage(m) => m,
            ConfigError::Help => "help".into(),
        }
    }

    #[test]
    fn defaults_to_loopback_with_dev_origins() {
        let c = parse(&["--db", "j.sqlite"]).unwrap();
        assert_eq!(c, Config::loopback("j.sqlite".into()));
        assert_eq!(c.bind.to_string(), DEFAULT_BIND);
        assert_eq!(c.allowed_origins, DEFAULT_ORIGINS);
        let c = parse(&["--db", "j", "--bind", "[::1]:0"]).unwrap();
        assert!(c.bind.ip().is_loopback());
        let c = parse(&["--db", "j", "--allow-origin", "https://a.test:4173"]).unwrap();
        assert_eq!(c.allowed_origins, ["https://a.test:4173"]);
        assert_eq!(parse(&["--help"]), Err(ConfigError::Help));
        assert_eq!(message(&["-h"]), "help");
    }

    #[test]
    fn network_exposure_must_be_explicit() {
        assert!(message(&["--db", "j", "--bind", "0.0.0.0:8740"]).contains("add --lan"));
        assert!(
            message(&["--db", "j", "--bind", "10.0.0.2:1", "--lan"]).contains("--allow-origin")
        );
        let c = parse(&[
            "--db",
            "j",
            "--bind",
            "10.0.0.2:1",
            "--lan",
            "--allow-origin",
            "https://10.0.0.2:4173",
        ])
        .unwrap();
        assert_eq!(c.allowed_origins, ["https://10.0.0.2:4173"]);
    }

    #[test]
    fn rejects_malformed_arguments() {
        assert!(message(&[]).contains("--db <path> is required"));
        assert!(message(&["--db"]).contains("--db needs a value"));
        assert!(message(&["--db", "j", "--bind", "localhost"]).contains("not addr:port"));
        assert!(message(&["--db", "j", "serve"]).contains("unexpected argument"));
        for bad in [
            "*",
            "https://",
            "ftp://a",
            "https://a/path",
            "https://user@a",
            "http://a?q",
        ] {
            assert!(
                message(&["--db", "j", "--allow-origin", bad]).contains("must look like"),
                "{bad}"
            );
        }
        let long = format!("https://{}", "a".repeat(MAX_ORIGIN_BYTES));
        assert!(message(&["--db", "j", "--allow-origin", &long]).contains("must look like"));
        let mut many = vec!["--db", "j"];
        for _ in 0..=MAX_ORIGINS {
            many.extend(["--allow-origin", "http://a"]);
        }
        assert!(message(&many).contains("at most 16"));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_non_utf8_arguments() {
        use std::os::unix::ffi::OsStringExt;
        let bad = OsString::from_vec(vec![0xff]);
        let err = Config::parse([bad.clone()]).unwrap_err();
        assert_eq!(
            err,
            ConfigError::Usage("arguments must be valid UTF-8".into())
        );
        let err = Config::parse([OsString::from("--db"), bad]).unwrap_err();
        assert_eq!(err, ConfigError::Usage("--db needs a value".into()));
    }
}
