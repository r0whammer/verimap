//! File names that stay inside the folder on every system.

/// The longest accepted file name.
const MAX_NAME: usize = 64;

/// Names that Windows gives to devices, with any extension.
const DEVICES: [&str; 24] = [
    "aux", "con", "nul", "prn", "com0", "com1", "com2", "com3", "com4", "com5", "com6", "com7",
    "com8", "com9", "lpt0", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Whether a file may have this name.
///
/// Only lowercase ASCII letters, digits, `-`, `_` and `.` are allowed, with a
/// letter or digit at both ends. That leaves no way to write a folder, a
/// drive, `..`, a hidden file, a Windows data stream, or two names that differ
/// only in case.
pub(crate) fn is_safe(name: &str) -> bool {
    let plain = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    let device = name.split('.').next().unwrap_or_default();
    name.len() <= MAX_NAME
        && name.bytes().next().is_some_and(plain)
        && name.bytes().last().is_some_and(plain)
        && name
            .bytes()
            .all(|byte| plain(byte) || b"-_.".contains(&byte))
        && !DEVICES.contains(&device)
}

/// Outside text, made safe to show: control characters and direction marks
/// are escaped, and the rest is cut off.
pub(crate) fn shown(text: &str) -> String {
    let short: String = text.chars().take(80).collect();
    let more = if short.len() < text.len() { "…" } else { "" };
    format!("\"{}{more}\"", short.escape_debug())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_names_are_safe() {
        for name in [
            "splats.ply",
            "a",
            "0",
            "splats-phone.v2_x.ply",
            "console.ply",
            "com10",
        ] {
            assert!(is_safe(name), "{name}");
        }
        assert!(is_safe(&"a".repeat(64)));
    }

    #[test]
    fn names_that_could_leave_the_folder_or_mean_something_else_are_not() {
        for name in [
            "",
            ".",
            "..",
            "../splats.ply",
            "..\\splats.ply",
            "a/b",
            "a\\b",
            "/etc/passwd",
            "c:splats.ply",
            "c:\\splats.ply",
            "\\\\server\\share",
            "splats.ply:hidden",
            ".hidden",
            "splats.ply.",
            "splats.ply ",
            " splats.ply",
            "Splats.ply",
            "splats.PLY",
            "con",
            "nul.ply",
            "aux.tar.ply",
            "com1.ply",
            "lpt9",
            "conin$",
            "com¹",
            "späts.ply",
            "a\0b",
            "a\nb",
            "a*b",
            "~a",
        ] {
            assert!(!is_safe(name), "{name:?}");
        }
        assert!(!is_safe(&"a".repeat(65)));
    }

    #[test]
    fn outside_text_is_escaped_and_cut_before_it_is_shown() {
        assert_eq!(shown("a\n\u{202e}b"), "\"a\\n\\u{202e}b\"");
        assert_eq!(shown(&"é".repeat(81)), format!("\"{}…\"", "é".repeat(80)));
    }
}
