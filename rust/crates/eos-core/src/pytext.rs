//! File names as Python sees them: bytes decoded with `surrogateescape`.
//!
//! CPython 3.13 turns a file name into `str` with `os.fsdecode`: UTF-8, and every byte
//! that is not part of a valid sequence becomes the lone surrogate `U+DC00 + byte`
//! (`U+DC80` to `U+DCFF`). Python compares, lower-cases and prints such text by code
//! points. A Rust `String` cannot hold a lone surrogate, so text that Python builds from
//! a file name is kept here as code points, and where it ends in a message the surrogate
//! is written as its escape `\udcXX` (the only difference to Python's text).

use eos_time::pystr;

/// `os.fsdecode(bytes)` as code points.
pub fn fsdecode(bytes: &[u8]) -> Vec<u32> {
    let mut out = Vec::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        out.extend(chunk.valid().chars().map(u32::from));
        out.extend(chunk.invalid().iter().map(|&b| 0xDC00 + u32::from(b)));
    }
    out
}

/// Code points of a Rust string.
pub fn points(text: &str) -> Vec<u32> {
    text.chars().map(u32::from).collect()
}

/// The text of code points, a lone surrogate written as `\udcXX`.
pub fn text(points: &[u32]) -> String {
    let mut out = String::with_capacity(points.len());
    for &p in points {
        match char::from_u32(p) {
            Some(c) => out.push(c),
            None => out.push_str(&format!("\\u{p:04x}")),
        }
    }
    out
}

/// `str(path)` of a file name: [`fsdecode`] and [`text`].
pub fn fs_text(bytes: &[u8]) -> String {
    text(&fsdecode(bytes))
}

/// `repr(str)` of code points (`unicode_repr`), as [`pystr::repr`] writes it; a lone
/// surrogate is not printable and becomes `\udcXX`, as in Python.
pub fn repr(points: &[u32]) -> String {
    let has = |c: char| points.contains(&u32::from(c));
    let quote = if has('\'') && !has('"') { '"' } else { '\'' };
    let mut out = String::with_capacity(points.len() + 2);
    out.push(quote);
    for &code in points {
        match char::from_u32(code) {
            Some('\\') => out.push_str("\\\\"),
            Some('\t') => out.push_str("\\t"),
            Some('\n') => out.push_str("\\n"),
            Some('\r') => out.push_str("\\r"),
            Some(c) if c == quote => {
                out.push('\\');
                out.push(c);
            }
            Some(_) if code < 0x20 || code == 0x7f => out.push_str(&format!("\\x{code:02x}")),
            Some(c) if code < 0x7f || pystr::is_printable(c) => out.push(c),
            _ if code <= 0xff => out.push_str(&format!("\\x{code:02x}")),
            _ if code <= 0xffff => out.push_str(&format!("\\u{code:04x}")),
            _ => out.push_str(&format!("\\U{code:08x}")),
        }
    }
    out.push(quote);
    out
}

/// `str.lower()` of code points: [`pystr::lower`] of each run of characters; a lone
/// surrogate has no case and ends the context of the final-sigma rule as the end of the
/// text does.
pub fn lower(points: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(points.len());
    let mut run = String::new();
    for &p in points {
        match char::from_u32(p) {
            Some(c) => run.push(c),
            None => {
                out.extend(pystr::lower(&run).chars().map(u32::from));
                run.clear();
                out.push(p);
            }
        }
    }
    out.extend(pystr::lower(&run).chars().map(u32::from));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surrogateescape() {
        // os.fsdecode(b"a\xff\xed\xa0\x80\xc3\xa9") == 'a\udcff\udced\udca0\udc80é'
        assert_eq!(
            fsdecode(b"a\xff\xed\xa0\x80\xc3\xa9"),
            vec![0x61, 0xDCFF, 0xDCED, 0xDCA0, 0xDC80, 0xE9]
        );
        assert_eq!(repr(&fsdecode(b"a\xff'")), "\"a\\udcff'\"");
        assert_eq!(text(&fsdecode(b"\xff")), "\\udcff");
    }
}
