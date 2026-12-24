//! The `verimap-testroom` command.

use std::ffi::OsString;
use std::process::ExitCode;
use std::time::Instant;

use crate::options::{Options, USAGE};
use crate::output::generate;

/// Runs the command. Exit codes: 0 when finished or for `--help`, 2 for bad
/// arguments, 1 when the files cannot be written.
pub fn main_with(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let args: Vec<_> = args.into_iter().collect();
    if args.iter().any(|arg| arg == "--help") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let (options, folder) = match Options::parse(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            eprintln!("verimap-testroom: {message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let start = Instant::now();
    if let Err(error) = generate(&options, &folder) {
        eprintln!("verimap-testroom: {}: {error}", folder.display());
        return ExitCode::FAILURE;
    }
    let Options {
        frames,
        width,
        height,
        ..
    } = options;
    let seconds = start.elapsed().as_secs_f64();
    println!(
        "verimap-testroom: {frames} frames of {width} x {height} in {seconds:.1} s, in {}",
        folder.display()
    );
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::tests::temp;

    #[test]
    fn exit_codes_tell_success_from_mistakes_and_failures() {
        let code = |args: &[&str]| format!("{:?}", main_with(args.iter().map(OsString::from)));
        let expect = |code: ExitCode| format!("{code:?}");
        let folder = temp("cli");
        let out = folder.to_str().unwrap();
        let tiny = ["small", out, "--size", "32x32", "--frames", "2"];
        assert_eq!(code(&["--help"]), expect(ExitCode::SUCCESS));
        assert_eq!(code(&["small", out, "--shiny"]), expect(ExitCode::from(2)));
        assert_eq!(code(&tiny), expect(ExitCode::SUCCESS));
        assert!(folder.join("transforms.json").exists());
        // A file is in the way.
        std::fs::remove_dir_all(&folder).unwrap();
        std::fs::write(&folder, "").unwrap();
        assert_eq!(code(&tiny), expect(ExitCode::FAILURE));
        std::fs::remove_file(folder).unwrap();
    }
}
