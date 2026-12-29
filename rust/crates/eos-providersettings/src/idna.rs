//! `name.encode("idna")` of CPython (`encodings/idna.py`, IDNA 2003): the ASCII form of a
//! host name.
//!
//! The tables of nameprep (RFC 3454) are those of the crate `stringprep`, the normalization
//! that of `unicode-normalization`. CPython uses the database of Unicode 3.2 for both. All
//! characters Unicode 3.2 has were compared with it, in a million names: only
//! [`differs`] lists other answers. CPython also takes characters of later versions, by the
//! rules of its own version of Unicode. A name with one of either is refused here in the form
//! of the codec, since another name would be another host.

use eos_pydantic::value::PyErrorValue;
use eos_time::pystr;
use stringprep::tables;
use unicode_normalization::UnicodeNormalization;

/// `UnicodeEncodeError` of a label: the first character, the one after the last, the reason.
struct Refused(usize, usize, String);

fn refused<T>(start: usize, end: usize, reason: impl Into<String>) -> Result<T, Refused> {
    Err(Refused(start, end, reason.into()))
}

/// `name.encode("idna")`.
///
/// # Errors
///
/// `UnicodeEncodeError` with the text of the codec. Its position counts from the start of
/// the label in `name`, but within the label as nameprep changed it.
pub fn encode(name: &str) -> Result<String, PyErrorValue> {
    if name.is_ascii() {
        return check_ascii(name).map(|()| name.to_owned());
    }
    // `dots`
    let mut labels: Vec<&str> = name
        .split(['.', '\u{3002}', '\u{ff0e}', '\u{ff61}'])
        .collect();
    let trailing_dot = labels.last().is_some_and(|label| label.is_empty());
    if trailing_dot {
        labels.pop();
    }
    let mut encoded = Vec::with_capacity(labels.len());
    let mut offset = 0;
    for label in &labels {
        encoded.push(to_ascii(label).map_err(|Refused(start, end, reason)| {
            error(name, offset + start, offset + end, &reason)
        })?);
        offset += label.chars().count() + 1;
    }
    let dot = if trailing_dot { "." } else { "" };
    Ok(encoded.join(".") + dot)
}

/// `str(UnicodeEncodeError("idna", name, start, end, reason))`.
fn error(name: &str, start: usize, end: usize, reason: &str) -> PyErrorValue {
    let what = match name.chars().nth(start).map(u32::from) {
        Some(code) if end == start + 1 => {
            let code = match code {
                0..=0xFF => format!("\\x{code:02x}"),
                0x100..=0xFFFF => format!("\\u{code:04x}"),
                _ => format!("\\U{code:08x}"),
            };
            format!("character '{code}' in position {start}")
        }
        _ => format!("characters in position {start}-{}", end - 1),
    };
    PyErrorValue {
        class: "UnicodeEncodeError".to_owned(),
        message: format!("'idna' codec can't encode {what}: {reason}"),
    }
}

/// `name.encode("idna")` of an ASCII name (the fast path of `encodings/idna.py`): every
/// label but the last must be non-empty, every label shorter than 64 characters.
///
/// # Errors
///
/// `UnicodeEncodeError` with the position of the label, as the codec gives it.
fn check_ascii(name: &str) -> Result<(), PyErrorValue> {
    if name.is_empty() {
        return Ok(());
    }
    let last = name.rfind('.').map_or(0, |dot| dot + 1);
    let mut start = 0;
    for label in name.split('.') {
        if label.is_empty() && start < last {
            return Err(error(name, start, start + 1, "label empty"));
        }
        start += label.len() + 1;
    }
    start = 0;
    for label in name.split('.') {
        if label.len() >= 64 {
            return Err(error(name, start, start + label.len(), "label too long"));
        }
        start += label.len() + 1;
    }
    Ok(())
}

/// `ToASCII`: a label of 1 to 63 characters.
fn to_ascii(label: &str) -> Result<String, Refused> {
    let prepared = if label.is_ascii() {
        label.to_owned()
    } else {
        nameprep(label)?
    };
    let count = prepared.chars().count();
    let encoded = if prepared.is_ascii() {
        prepared
    } else {
        if prepared.to_lowercase().starts_with("xn--") {
            return refused(0, 4, "Label starts with ACE prefix");
        }
        match punycode(&prepared) {
            Some(code) => format!("xn--{code}"),
            None => return refused(0, count, "label too long"),
        }
    };
    match encoded.len() {
        0 => refused(0, 1, "label empty"),
        1..64 => Ok(encoded),
        _ => refused(0, count, "label too long"),
    }
}

/// Whether CPython may give another answer for a name with this character: one that Unicode
/// 3.2 does not have, one that got a lower-case form later, or one of five ideographs whose
/// normalization was corrected later.
fn differs(c: char) -> bool {
    tables::unassigned_code_point(c)
        || matches!(
            c,
            '\u{4c0}'
                | '\u{10a0}'..='\u{10c5}'
                | '\u{13a0}'..='\u{13f4}'
                | '\u{2132}'
                | '\u{2183}'
                | '\u{2f868}'
                | '\u{2f874}'
                | '\u{2f91f}'
                | '\u{2f95f}'
                | '\u{2f9bf}'
        )
}

/// Table D.2: written from left to right in Unicode 3.2. The crate has the classes of a later
/// version; they were compared for every character that can get here.
fn is_left_to_right(c: char) -> bool {
    match c {
        '\u{cbf}' | '\u{cc6}' | '\u{1734}' | '\u{2800}'..='\u{28ff}' | '\u{302e}' | '\u{302f}' => {
            false
        }
        '\u{17b4}' | '\u{17b5}' | '\u{1885}' | '\u{1886}' => true,
        c => tables::bidi_l(c),
    }
}

/// `nameprep`: case folding, NFKC, and the checks of the result.
fn nameprep(label: &str) -> Result<String, Refused> {
    let invalid = |(index, c): (usize, char)| {
        let reason = format!(
            "Invalid character {}",
            pystr::repr(c.encode_utf8(&mut [0; 4]))
        );
        Err(Refused(index, index + 1, reason))
    };
    if let Some(found) = label.chars().enumerate().find(|(_, c)| differs(*c)) {
        return invalid(found);
    }
    let prepared: String = label
        .chars()
        .filter(|c| !tables::commonly_mapped_to_nothing(*c))
        .flat_map(tables::case_fold_for_nfkc)
        .nfkc()
        .collect();
    let prohibited = |c| {
        tables::non_ascii_space_character(c)
            || tables::non_ascii_control_character(c)
            || tables::private_use(c)
            || tables::non_character_code_point(c)
            || tables::inappropriate_for_plain_text(c)
            || tables::inappropriate_for_canonical_representation(c)
            || tables::change_display_properties_or_deprecated(c)
            || tables::tagging_character(c)
    };
    if let Some(found) = prepared.chars().enumerate().find(|(_, c)| prohibited(*c)) {
        return invalid(found);
    }
    if prepared.contains(tables::bidi_r_or_al) {
        if let Some(index) = prepared.chars().position(is_left_to_right) {
            return refused(index, index + 1, "Violation of BIDI requirement 2");
        }
        if !prepared.starts_with(tables::bidi_r_or_al) {
            return refused(0, 1, "Violation of BIDI requirement 3");
        }
        if !prepared.ends_with(tables::bidi_r_or_al) {
            let count = prepared.chars().count();
            return refused(count - 1, count, "Violation of BIDI requirement 3");
        }
    }
    Ok(prepared)
}

/// Punycode of a label (RFC 3492, section 6.3); `None` on overflow.
fn punycode(label: &str) -> Option<String> {
    const BASE: u32 = 36;
    const T_MIN: u32 = 1;
    const T_MAX: u32 = 26;
    let digit = |value: u32| -> char {
        // 0..=25 is a..=z, 26..=35 is 0..=9.
        char::from_digit(if value < 26 { value + 10 } else { value - 26 }, BASE).unwrap_or('0')
    };
    let mut output: String = label.chars().filter(char::is_ascii).collect();
    let basic = u32::try_from(output.len()).ok()?;
    if basic > 0 {
        output.push('-');
    }
    let (mut code, mut delta, mut bias, mut handled) = (128_u32, 0_u32, 72_u32, basic);
    let total = u32::try_from(label.chars().count()).ok()?;
    while handled < total {
        let next = label.chars().map(u32::from).filter(|c| *c >= code).min()?;
        delta = delta.checked_add((next - code).checked_mul(handled + 1)?)?;
        code = next;
        for character in label.chars().map(u32::from) {
            if character < code {
                delta = delta.checked_add(1)?;
            }
            if character == code {
                let mut rest = delta;
                let mut k = BASE;
                loop {
                    let threshold = k.saturating_sub(bias).clamp(T_MIN, T_MAX);
                    if rest < threshold {
                        break;
                    }
                    output.push(digit(threshold + (rest - threshold) % (BASE - threshold)));
                    rest = (rest - threshold) / (BASE - threshold);
                    k += BASE;
                }
                output.push(digit(rest));
                delta = if handled == basic {
                    delta / 700
                } else {
                    delta / 2
                };
                delta += delta / (handled + 1);
                let mut steps = 0;
                while delta > ((BASE - T_MIN) * T_MAX) / 2 {
                    delta /= BASE - T_MIN;
                    steps += BASE;
                }
                bias = steps + (BASE - T_MIN + 1) * delta / (delta + 38);
                delta = 0;
                handled += 1;
            }
        }
        delta = delta.checked_add(1)?;
        code += 1;
    }
    Some(output)
}

#[cfg(test)]
mod tests {
    use super::encode;

    /// CPython 3.13 encodes these names, with the characters Unicode got after 3.2 as they
    /// are or by the lower-case forms of Unicode 15.1. Here they are refused.
    #[test]
    fn names_that_may_be_encoded_otherwise_are_refused() {
        for (name, python, code) in [
            ("a.\u{1d2c}.example", "a.xn--z8f.example", "\\u1d2c"),
            ("a.\u{1f600}.example", "a.xn--e28h.example", "\\U0001f600"),
            ("a.\u{10a0}.example", "a.xn--rkj.example", "\\u10a0"),
        ] {
            let error = encode(name).unwrap_err();
            assert_eq!(error.class, "UnicodeEncodeError", "{python}");
            let start = format!("'idna' codec can't encode character '{code}' in position 2: ");
            assert!(error.message.starts_with(&start), "{}", error.message);
        }
    }
}
