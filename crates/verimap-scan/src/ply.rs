//! The header of a binary `.ply` file.

use std::io::{BufRead, Read};

use crate::{
    error::{Problem, bad},
    names::shown,
};

/// The longest accepted header, in bytes.
const MAX_HEADER: u64 = 64 * 1024;
/// More than the 62 values that a splat can have.
const MAX_PROPERTIES: usize = 64;

/// One value of an element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Property {
    /// A 32-bit floating point number with this name.
    Number(String),
    /// The corners of a face: their number as a byte, then 32-bit indices.
    Corners,
}

/// A list of equal records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Element {
    pub name: String,
    pub count: usize,
    pub properties: Vec<Property>,
}

/// What the header says about the data after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Header {
    pub elements: Vec<Element>,
    /// Length of the header itself, in bytes.
    pub bytes: u64,
}

/// Reads the header and leaves the reader at the first record.
pub(crate) fn read_header(reader: &mut impl BufRead) -> Result<Header, Problem> {
    let mut reader = reader.take(MAX_HEADER);
    let mut next = || -> Result<String, Problem> {
        let mut line = Vec::new();
        reader.read_until(b'\n', &mut line)?;
        match str::from_utf8(&line) {
            Ok(text) if text.ends_with('\n') => Ok(text.trim_end().to_owned()),
            _ => bad("its header does not end"),
        }
    };
    if next()? != "ply" || next()? != "format binary_little_endian 1.0" {
        return bad("it is not a binary little-endian .ply file");
    }
    let mut elements: Vec<Element> = Vec::new();
    loop {
        let line = next()?;
        let words: Vec<&str> = line.split_ascii_whitespace().collect();
        let property = match words.as_slice() {
            ["end_header"] => break,
            ["comment" | "obj_info", ..] => continue,
            ["element", name @ ("vertex" | "face"), count] if elements.len() < 2 => {
                let Some(count) = number(count) else {
                    return bad("its header has an unreadable number");
                };
                elements.push(Element {
                    name: (*name).to_owned(),
                    count,
                    properties: Vec::new(),
                });
                continue;
            }
            ["property", "float" | "float32", name] => Property::Number((*name).to_owned()),
            [
                "property",
                "list",
                "uchar" | "uint8",
                "int" | "int32" | "uint" | "uint32",
                "vertex_indices" | "vertex_index",
            ] => Property::Corners,
            _ => {
                return bad(format!(
                    "its header has an unsupported line {}",
                    shown(&line)
                ));
            }
        };
        match elements.last_mut() {
            Some(element) if element.properties.len() < MAX_PROPERTIES => {
                element.properties.push(property);
            }
            _ => return bad("its header has too many values or one in the wrong place"),
        }
    }
    let bytes = MAX_HEADER - reader.limit();
    Ok(Header { elements, bytes })
}

/// Digits only. Leading zeros are fine: Spirula writes them.
fn number(text: &str) -> Option<usize> {
    let digits = text.bytes().all(|byte| byte.is_ascii_digit());
    digits.then(|| text.parse().ok()).flatten()
}

/// A little-endian number inside a record. Outside of it, NaN, which every
/// check refuses.
pub(crate) fn float_at(record: &[u8], at: usize) -> f32 {
    let bytes = record.get(at..).and_then(<[u8]>::first_chunk);
    bytes.map_or(f32::NAN, |bytes| f32::from_le_bytes(*bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &[u8]) -> Result<Header, String> {
        let mut rest = text;
        match read_header(&mut rest) {
            Ok(header) => {
                assert_eq!(header.bytes, (text.len() - rest.len()) as u64);
                Ok(header)
            }
            Err(Problem::Content(reason)) => Err(reason),
            Err(Problem::Read(error)) => panic!("{error}"),
        }
    }

    const START: &str = "ply\nformat binary_little_endian 1.0\n";

    #[test]
    fn reads_what_the_tools_write() {
        let text = format!(
            "{START}comment by a tool\nobj_info x\nelement vertex 007\nproperty float x\n\
             property float32 y\nelement face 2\nproperty list uchar int vertex_indices\n\
             end_header\nDATA"
        );
        let header = read(text.as_bytes()).unwrap();
        let [vertex, face] = header.elements.as_slice() else {
            panic!("two elements");
        };
        assert_eq!((vertex.name.as_str(), vertex.count), ("vertex", 7));
        let names = ["x", "y"].map(|name| Property::Number(name.into()));
        assert_eq!(vertex.properties, names);
        assert_eq!((face.name.as_str(), face.count), ("face", 2));
        assert_eq!(face.properties, [Property::Corners]);
        // Windows line ends.
        assert!(read(text.replace('\n', "\r\n").as_bytes()).is_ok());
    }

    #[test]
    fn refuses_other_headers() {
        let many = "property float x\n".repeat(MAX_PROPERTIES + 1);
        for (text, reason) in [
            ("", "does not end"),
            ("ply", "does not end"),
            ("plywood\n", "not a binary"),
            ("ply\nformat ascii 1.0\n", "not a binary"),
            (&format!("{START}element vertex 1\n"), "does not end"),
            (&format!("{START}element vertex -1\n"), "unreadable number"),
            (
                &format!("{START}element vertex 99999999999999999999\n"),
                "unreadable number",
            ),
            (
                &format!("{START}element edge 1\n"),
                "unsupported line \"element edge 1\"",
            ),
            (
                &format!("{START}{}", "element face 1\n".repeat(3)),
                "unsupported line",
            ),
            (&format!("{START}property float x\n"), "wrong place"),
            (
                &format!("{START}element vertex 1\n{many}"),
                "too many values",
            ),
            (&format!("{START}property double x\n"), "unsupported line"),
            (
                &format!("{START}comment {}", "a".repeat(70_000)),
                "does not end",
            ),
        ] {
            let error = read(text.as_bytes()).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
        assert!(read(b"\xff\n").unwrap_err().contains("does not end"));
    }

    #[test]
    fn a_number_outside_the_record_is_not_a_number() {
        let record = 1.5_f32.to_le_bytes();
        assert_eq!(float_at(&record, 0), 1.5);
        assert!(float_at(&record, 1).is_nan());
        assert!(float_at(&record, 9).is_nan());
    }
}
