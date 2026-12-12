//! The string functions of Python and of pydantic that the schema names use.

use std::sync::OnceLock;

use regex::Regex;

use crate::error::SchemaError;

/// `name.title()` of Python for an ASCII name.
///
/// # Errors
///
/// [`SchemaError::Unsupported`] for a name with a character outside ASCII: Python's title
/// case of those follows the Unicode tables, which the port leaves out.
pub fn title(name: &str) -> Result<String, SchemaError> {
    if !name.is_ascii() {
        return Err(SchemaError::Unsupported(format!(
            "str.title() of the non-ASCII name {name:?}"
        )));
    }
    let mut out = String::with_capacity(name.len());
    let mut previous_is_cased = false;
    for character in name.chars() {
        if character.is_ascii_alphabetic() {
            if previous_is_cased {
                out.push(character.to_ascii_lowercase());
            } else {
                out.push(character.to_ascii_uppercase());
            }
            previous_is_cased = true;
        } else {
            out.push(character);
            previous_is_cased = false;
        }
    }
    Ok(out)
}

/// `get_title_from_name` of pydantic: `name.title().replace('_', ' ').strip()`.
///
/// # Errors
///
/// As [`title`].
pub fn title_from_name(name: &str) -> Result<String, SchemaError> {
    Ok(py_strip(&title(name)?.replace('_', " ")).to_owned())
}

/// `str.strip()` of Python: Unicode white space and the separators `\x1c` to `\x1f`.
#[must_use]
pub fn py_strip(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || ('\x1c'..='\x1f').contains(&c))
}

/// `str.expandtabs()` of Python (tab size 8; the column restarts after `\n` and `\r`).
fn expand_tabs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut column = 0_usize;
    for character in text.chars() {
        match character {
            '\t' => {
                let spaces = 8 - column % 8;
                out.extend(std::iter::repeat_n(' ', spaces));
                column += spaces;
            }
            '\n' | '\r' => {
                out.push(character);
                column = 0;
            }
            other => {
                out.push(other);
                column += 1;
            }
        }
    }
    out
}

/// `inspect.cleandoc(doc)` of Python 3.13.
#[must_use]
pub fn cleandoc(doc: &str) -> String {
    let expanded = expand_tabs(doc);
    let mut lines: Vec<Vec<char>> = expanded.split('\n').map(|l| l.chars().collect()).collect();
    let mut margin = usize::MAX;
    for line in lines.iter().skip(1) {
        let content = line.iter().skip_while(|c| **c == ' ').count();
        if content > 0 {
            margin = margin.min(line.len() - content);
        }
    }
    if let Some(first) = lines.first_mut() {
        let skip = first.iter().take_while(|c| **c == ' ').count();
        first.drain(..skip);
    }
    if margin < usize::MAX {
        for line in lines.iter_mut().skip(1) {
            let cut = margin.min(line.len());
            line.drain(..cut);
        }
    }
    while lines.last().is_some_and(Vec::is_empty) {
        lines.pop();
    }
    while lines.first().is_some_and(Vec::is_empty) {
        lines.remove(0);
    }
    lines
        .iter()
        .map(|line| line.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

/// `normalize_name` of pydantic's `GenerateJsonSchema`:
/// `re.sub(r'[^a-zA-Z0-9.\-_]', '_', name).replace('.', '__')`.
#[must_use]
pub fn normalize_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for character in name.chars() {
        match character {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' => out.push(character),
            '.' => out.push_str("__"),
            _ => out.push('_'),
        }
    }
    out
}

/// The names `get_defs_ref` derives from a core reference: the reference without the
/// object ids (`module.Qualname`) and its short form (`Qualname`).
pub(crate) fn core_ref_names(core_ref: &str) -> (String, String) {
    static MODULES: OnceLock<Regex> = OnceLock::new();
    let modules = MODULES.get_or_init(|| {
        Regex::new(r"(?:[^.\[\]]+\.)+([^.\[\]]+)").unwrap_or_else(|_| unreachable!())
    });
    // re.split(r'([\][,])', core_ref): the parts and the separators between them.
    let mut components: Vec<String> = Vec::new();
    let mut current = String::new();
    for character in core_ref.chars() {
        if matches!(character, '[' | ']' | ',') {
            components.push(std::mem::take(&mut current));
            components.push(character.to_string());
        } else {
            current.push(character);
        }
    }
    components.push(current);
    let components: Vec<String> = components
        .into_iter()
        .map(|part| match part.rsplit_once(':') {
            Some((head, _)) => head.to_owned(),
            None => part,
        })
        .collect();
    let without_id = components.concat();
    let short = components
        .iter()
        .map(|part| modules.replace_all(part, "$1").into_owned())
        .collect::<Vec<_>>()
        .concat();
    (without_id, short)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_follows_python() {
        assert_eq!(
            title_from_name("my_field2x").ok(),
            Some("My Field2X".to_owned())
        );
        assert_eq!(
            title_from_name("_private_").ok(),
            Some("Private".to_owned())
        );
        assert_eq!(title_from_name("aBC").ok(), Some("Abc".to_owned()));
    }

    #[test]
    fn cleandoc_follows_python() {
        assert_eq!(
            cleandoc("  First.\n\n    Second\n      third\n  "),
            "First.\n\nSecond\n  third"
        );
        assert_eq!(cleandoc("\n\tTab.\n"), "Tab.");
    }

    #[test]
    fn core_ref_names_drop_modules_and_ids() {
        let (full, short) = core_ref_names("a.b.Model:123[x.Y:4,int]");
        assert_eq!(full, "a.b.Model[x.Y,int]");
        assert_eq!(short, "Model[Y,int]");
        assert_eq!(normalize_name(&full), "a__b__Model_x__Y_int_");
    }
}
