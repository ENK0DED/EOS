//! Read only the header, day divs, labels and lists used by ClearOutside.
//! A forward cursor consumes each tag once. Counters track nested divs and
//! spans, without building a tree or searching from every candidate opener.

use crate::request::MAX_BYTES;
use eos_data::{DataError, Result};
use regex::Regex;
use std::sync::LazyLock;

static TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^<(/?[a-zA-Z][a-zA-Z0-9_-]*)(?:[^<>"']|"[^"]*"|'[^']*')*>"#)
        .expect("constant tag pattern")
});
static DAY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)\sid\s*=\s*["']?day_[0-9]"#).expect("constant day pattern"));
static LABEL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\sclass\s*=\s*["'][^"']*\bfc_detail_label\b"#)
        .expect("constant label pattern")
});
static DIRECTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([0-9]+)°").expect("constant angle pattern"));

#[derive(Default)]
pub(crate) struct Day {
    pub labels: Vec<String>,
    pub tables: Vec<Vec<Item>>,
}

#[derive(Default)]
pub(crate) struct Item {
    pub text: String,
    pub title: Option<String>,
    pub angle: Option<f64>,
}

pub(crate) fn schema(detail: impl std::fmt::Display) -> DataError {
    DataError::value(format!("Clearoutside schema change. {detail}"))
}

fn unescape(s: &str) -> String {
    s.replace("&deg;", "°")
        .replace("&#176;", "°")
        .replace("&#xB0;", "°")
        .replace("&nbsp;", "\u{a0}")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

#[derive(Default)]
struct Reader {
    header: Option<String>,
    heading: Option<String>,
    days: Vec<Day>,
    divs: usize,
    spans: usize,
    in_list: bool,
    in_title: bool,
    item: Option<Item>,
}

impl Reader {
    fn text(&mut self, s: &str) -> Result<()> {
        let target = if let Some(h) = &mut self.heading {
            Some(h)
        } else if self.spans > 0 {
            self.days.last_mut().and_then(|d| d.labels.last_mut())
        } else if let Some(item) = &mut self.item {
            if self.in_title {
                item.title.as_mut()
            } else {
                Some(&mut item.text)
            }
        } else {
            None
        };
        if let Some(out) = target {
            if out.len() + s.len() > 4096 {
                return Err(schema("Overlong forecast field."));
            }
            out.push_str(&unescape(s));
        }
        Ok(())
    }

    fn tag(&mut self, name: &str, tag: &str) -> Result<()> {
        if name == "h2" && self.header.is_none() {
            self.heading = Some(String::new());
        }
        if name == "/h2"
            && let Some(h) = self.heading.take()
            && h.starts_with("Generated:")
        {
            self.header = Some(h);
        }
        if name == "div" && DAY.is_match(tag) {
            if self.divs != 0 || self.days.len() >= 32 {
                return Err(schema("Invalid day tables."));
            }
            self.days.push(Day::default());
            self.divs = 1;
            return Ok(());
        }
        if self.divs == 0 {
            return Ok(());
        }
        let day = self.days.last_mut().ok_or_else(|| schema("Missing day."))?;
        match name {
            "div" => self.divs += 1,
            "/div" => {
                self.divs -= 1;
                if self.divs == 0 && (self.in_list || self.spans != 0) {
                    return Err(schema("Unclosed forecast detail."));
                }
            }
            "span" if self.spans > 0 => self.spans += 1,
            "span" if LABEL.is_match(tag) => {
                if day.labels.len() >= 64 {
                    return Err(schema("Too many labels."));
                }
                self.spans = 1;
                day.labels.push(String::new());
            }
            "/span" if self.spans > 0 => self.spans -= 1,
            "ul" => {
                if self.in_list || day.tables.len() >= 65 {
                    return Err(schema("Invalid detail table."));
                }
                self.in_list = true;
                day.tables.push(vec![]);
            }
            "/ul" => {
                if self.item.is_some() {
                    return Err(schema("Unclosed forecast value."));
                }
                self.in_list = false;
            }
            "li" if self.in_list => {
                if self.item.is_some() {
                    return Err(schema("Nested forecast values."));
                }
                self.item = Some(Item::default());
            }
            "/li" if self.in_list => {
                let table = day
                    .tables
                    .last_mut()
                    .ok_or_else(|| schema("Missing table."))?;
                if table.len() >= 64 {
                    return Err(schema("Too many forecast values."));
                }
                table.push(self.item.take().ok_or_else(|| schema("Missing value."))?);
                self.in_title = false;
            }
            "title" if let Some(item) = &mut self.item => {
                self.in_title = true;
                item.title = Some(String::new());
            }
            "/title" => self.in_title = false,
            _ => {}
        }
        if let Some(item) = &mut self.item
            && item.angle.is_none()
        {
            item.angle = DIRECTION
                .captures(&unescape(tag))
                .and_then(|m| m.get(1)?.as_str().parse().ok());
        }
        Ok(())
    }
}

/// A page is bounded before decoding, including when it came from the file cache.
pub(crate) fn read(body: &[u8]) -> Result<(String, Vec<Day>)> {
    if body.len() > MAX_BYTES {
        return Err(schema("Forecast exceeds 2 MiB."));
    }
    let mut rest = std::str::from_utf8(body).map_err(|_| schema("Expected UTF-8 forecast."))?;
    let mut reader = Reader::default();
    while let Some((text, after)) = rest.split_once('<') {
        reader.text(text)?;
        if let Some(comment) = after.strip_prefix("!--") {
            rest = comment.split_once("-->").map_or("", |(_, tail)| tail);
            continue;
        }
        let start = &rest[text.len()..];
        let Some(captures) = TAG.captures(start) else {
            if after.starts_with('/')
                || after
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphabetic)
            {
                return Err(schema("Malformed forecast tag."));
            }
            rest = after;
            continue;
        };
        let tag = &captures[0];
        let name = captures[1].to_ascii_lowercase();
        rest = &start[tag.len()..];
        if matches!(name.as_str(), "script" | "style") {
            rest = rest
                .split_once(&format!("</{name}>"))
                .map_or("", |(_, tail)| tail);
            continue;
        }
        reader.tag(&name, tag)?;
    }
    let h = reader.header.ok_or_else(|| {
        schema(format!(
            "Could not get '<h2>Generated:', got None from {}.",
            eos_requests::bytes_repr(body)
        ))
    })?;
    if reader.divs != 0 {
        return Err(schema("Unclosed day table."));
    }
    Ok((h, reader.days))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_day_values_outside_comments_and_scripts_are_read() {
        let page = br#"<script><div id="day_9"></script><!--<div id="day_1">-->
            <h2>Generated: test</h2><div id='day_0'><span class='fc_detail_label'>
            <span>Temperature (&deg;C)</span></span><ul><li title="from 12&deg;">
            <span>2.5</span></li></ul></div>"#;
        let (header, days) = read(page).unwrap();
        assert_eq!(header, "Generated: test");
        assert_eq!(days.len(), 1);
        assert_eq!(days[0].labels[0].trim(), "Temperature (°C)");
        let cell = &days[0].tables[0][0];
        assert_eq!(cell.angle, Some(12.0));
        assert_eq!(cell.text.trim(), "2.5");
    }

    #[test]
    fn incomplete_tables_and_invalid_text_are_errors() {
        for body in [
            b"\xff".as_slice(),
            b"<h2>Generated:</h2><div id='day_0'><ul><li>1</div>",
            b"<h2>Generated:</h2><div id='day_0'><ul><ul></ul></ul></div>",
            b"<div id='day_0",
            b"</div title='unfinished",
        ] {
            assert!(read(body).is_err());
        }
    }
}
