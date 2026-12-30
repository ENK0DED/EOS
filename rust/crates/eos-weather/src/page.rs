//! HTML5 extraction for `prediction/weatherclearoutside.py:WeatherClearOutside`.
//! A detail belongs to its own row, regardless of the order of the rows or
//! the number of wrappers between the label and the list.

use crate::request::MAX_BYTES;
use eos_data::{DataError, Result};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use std::collections::BTreeMap;
use std::sync::LazyLock;

static DIRECTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([0-9]+)°").expect("constant angle pattern"));

pub(crate) type Day = Vec<(String, Vec<Item>)>;

#[derive(Debug)]
pub(crate) struct Item {
    pub text: String,
    pub angle: Option<f64>,
}

/// The start of the errors about a page that is not as expected.
pub(crate) const CHANGED: &str = "Clearoutside schema change.";

pub(crate) fn schema(detail: impl std::fmt::Display) -> DataError {
    DataError::value(format!("{CHANGED} {detail}"))
}

fn selector(css: &str) -> Selector {
    Selector::parse(css).expect("constant forecast selector")
}

fn text(element: ElementRef<'_>) -> Result<String> {
    let mut value = String::new();
    for part in element.text() {
        if value.len() + part.len() > 4096 {
            return Err(schema("Overlong forecast field."));
        }
        value.push_str(part);
    }
    Ok(value)
}

fn item(cell: ElementRef<'_>, name: &str, rolling: bool) -> Result<Item> {
    // BeautifulSoup's li.title finds a child, not the title attribute.
    let content = if matches!(name, "Precipitation Type" | "Chance of Frost") {
        cell.descendent_elements()
            .find(|e| e.value().name() == "title")
            .unwrap_or(cell)
    } else {
        cell
    };
    let angle = if name == "Wind Speed/Direction (mph)" {
        cell.descendent_elements()
            .filter_map(|e| e.attr("title"))
            .find_map(|s| DIRECTION.captures(s)?.get(1)?.as_str().parse().ok())
    } else {
        None
    };
    let mut value = text(content)?;
    // The rolling site sometimes supplies just the tooltip of an icon.
    if rolling
        && value.trim().is_empty()
        && matches!(name, "Precipitation Type" | "Chance of Frost")
        && let Some(label) = cell.attr("title").filter(|s| s.len() <= 128)
    {
        value = label.to_owned();
    }
    Ok(Item { text: value, angle })
}

fn day(block: ElementRef<'_>, rolling: bool) -> Result<Day> {
    static LABEL: LazyLock<Selector> = LazyLock::new(|| selector(".fc_detail_label"));
    static LIST: LazyLock<Selector> = LazyLock::new(|| selector("ul"));
    static NESTED: LazyLock<Selector> =
        LazyLock::new(|| selector("ul ul, .fc_detail_row .fc_detail_row"));
    static ROW: LazyLock<Selector> = LazyLock::new(|| selector(".fc_detail_row"));
    let count = block.select(&LABEL).take(65).count();
    if !(18..=64).contains(&count) {
        return Err(schema(format!(
            "Unexpected number ({count}) of `fc_detail_label`."
        )));
    }
    let mut lists = 0;
    for ul in block.select(&LIST) {
        lists += 1;
        if lists > 65 || ul.child_elements().take(65).count() > 64 {
            return Err(schema("Invalid detail table."));
        }
    }
    if block.select(&NESTED).next().is_some() {
        return Err(schema("Invalid detail table."));
    }
    // A bare list beside the rows has no label. Lists in other components
    // (ratings, navigation) never supply weather values.
    if block.child_elements().any(|e| e.value().name() == "ul") {
        return Err(schema(format!(
            "Unexpected number ({lists}) of 'ul' for details {count}. Should be one extra only."
        )));
    }
    let mut details = Day::with_capacity(count);
    for row in block.select(&ROW) {
        let mut labels = row.select(&LABEL);
        let mut lists = row.select(&LIST);
        let (Some(name), Some(values), None, None) =
            (labels.next(), lists.next(), labels.next(), lists.next())
        else {
            return Err(schema("Expected one label and one list per detail row."));
        };
        let name = text(name)?.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut items = Vec::with_capacity(24);
        for cell in values.child_elements() {
            if cell.value().name() != "li" {
                return Err(schema("Invalid forecast values."));
            }
            items.push(item(cell, &name, rolling)?);
        }
        if name.is_empty() || details.iter().any(|(label, _)| *label == name) {
            return Err(schema("Empty or duplicate forecast label."));
        }
        details.push((name, items));
    }
    if details.len() != count {
        return Err(schema("Forecast label without a detail row."));
    }
    Ok(details)
}

pub(crate) struct Page {
    pub header: String,
    /// The element of the header, for an error.
    pub heading: String,
    pub days: Vec<Result<Day>>,
    pub first_hour: Option<u8>,
}

// Each block is a rolling 24-hour period. Check that the time labels
// correspond one-to-one with the forecast values before trusting their order.
fn rolling_hour(blocks: &BTreeMap<&str, ElementRef<'_>>, days: &[Result<Day>]) -> Result<u8> {
    static RATINGS: LazyLock<Selector> = LazyLock::new(|| selector(".fc_hour_ratings li"));
    let mut first = None;
    for (block, day) in blocks.values().zip(days) {
        let Ok(details) = day else { continue };
        // Supplementary rows may contain a single daily note. Use a
        // required hourly field even when the site changes the row order.
        let (_, temperatures) = details
            .iter()
            .find(|(label, _)| label == "Temperature (°C)")
            .ok_or_else(|| schema("Missing hourly temperature."))?;
        let mut count = 0;
        for cell in block.select(&RATINGS) {
            let hour = text(cell)?
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u8>().ok())
                .filter(|&v| v < 24)
                .ok_or_else(|| schema("Invalid forecast hour."))?;
            if count >= 24
                || hour as usize != (usize::from(*first.get_or_insert(hour)) + count) % 24
            {
                return Err(schema("Discontinuous forecast hours."));
            }
            count += 1;
        }
        if count != temperatures.len() {
            return Err(schema("Forecast hour count differs from the weather data."));
        }
    }
    first.ok_or_else(|| schema("No forecast hours."))
}

/// A page is bounded before decoding, including when it came from the file cache.
/// Keep day errors in order for the reference's partial writes on a cold start.
pub(crate) fn read(body: &[u8], rolling: bool) -> Result<Page> {
    if body.len() > MAX_BYTES {
        return Err(schema("Forecast exceeds 2 MiB."));
    }
    let html = std::str::from_utf8(body).map_err(|_| schema("Expected UTF-8 forecast."))?;
    // Cap markup density before building the HTML5 tree. The fixture has
    // fewer than 10,000 opening delimiters, including comments and scripts.
    if html.matches('<').take(65_537).count() > 65_536 {
        return Err(schema("Too much forecast markup."));
    }
    static HEADING: LazyLock<Selector> = LazyLock::new(|| selector("h2"));
    static BLOCK: LazyLock<Selector> = LazyLock::new(|| selector("[id^=day_]"));
    let document = Html::parse_document(html);
    let mut header = None;
    for heading in document.select(&HEADING) {
        let value = text(heading)?;
        if value.trim_start().starts_with("Generated:") {
            header = Some((
                value.split_whitespace().collect::<Vec<_>>().join(" "),
                heading.html(),
            ));
            break;
        }
    }
    let (header, heading) = header.ok_or_else(|| {
        schema(format!(
            "Could not get '<h2>Generated:', got None from {}.",
            eos_requests::bytes_repr(body)
        ))
    })?;
    let mut days = BTreeMap::new();
    for block in document.select(&BLOCK) {
        let Some(id) = block.attr("id").and_then(|s| s.strip_prefix("day_")) else {
            continue;
        };
        if !id.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if days.len() >= 32 || days.insert(id, block).is_some() {
            return Err(schema("Invalid day tables."));
        }
    }
    if days.len() != 7 {
        return Err(schema(format!(
            "Found {} day tables, expected 7.",
            days.len()
        )));
    }
    if days.keys().copied().ne(["0", "1", "2", "3", "4", "5", "6"]) {
        return Err(schema("Expected day_0 through day_6."));
    }
    let details: Vec<_> = days.values().map(|&block| day(block, rolling)).collect();
    let first_hour = rolling.then(|| rolling_hour(&days, &details)).transpose()?;
    Ok(Page {
        header,
        heading,
        first_hour,
        days: details,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = include_str!("../../../../tests/testdata/weatherforecast_clearout_1.html");

    fn swap_first_two(html: &str, marker: &str) -> String {
        let starts = html
            .match_indices(marker)
            .take(3)
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        let (a, b, c) = (starts[0], starts[1], starts[2]);
        format!("{}{}{}{}", &html[..a], &html[b..c], &html[a..b], &html[c..])
    }

    #[test]
    fn wrappers_entities_and_reordered_days_and_rows_preserve_the_values() {
        let html = swap_first_two(PAGE, r#"<div class="fc_detail_row">"#);
        let html = swap_first_two(&html, r#"<div class="fc_day" id="day_"#)
            .replace("<h2>Generated:", "<h2> <b>Generated:</b>")
            .replace(r#"<span class="fc_detail_label"><span>Total Clouds (% Sky Obscured)</span></span>"#,
                r#"<section><strong class="new fc_detail_label">Total&nbsp; <b>Clouds</b> (% Sky Obscured)</strong></section>"#)
            .replace("Temperature (&deg;C)", "Temperature (&#xb0;C)")
            .replace(r#"<div class="fc_detail hidden-xs">"#,
                r#"<nav><ul><li>menu</li></ul></nav><div class="fc_detail hidden-xs">"#)
            .replace(r#"<li class="fc_cl_25">76</li>"#, r#"<LI class=fc_cl_25><i>76</i>"#)
            .replace("<h2>", "<!-- <div id=day_0> --><script>'<div id=day_0>'</script><h2>");
        let Page {
            header,
            days,
            first_hour,
            ..
        } = read(html.as_bytes(), true).unwrap();
        assert_eq!(first_hour, Some(16));
        assert!(header.starts_with("Generated:"));
        let first = days.into_iter().next().unwrap().unwrap();
        let cells = |name| &first.iter().find(|(key, _)| key == name).unwrap().1;
        assert_eq!(cells("Total Clouds (% Sky Obscured)")[0].text.trim(), "76");
        assert_eq!(cells("Low Clouds (% Sky Obscured)")[0].text.trim(), "40");
        assert_eq!(cells("Wind Speed/Direction (mph)")[0].angle, Some(82.0));
        assert_eq!(cells("Temperature (°C)").len(), 24);
        assert_eq!(cells("Chance of Frost")[0].text, "No Frost");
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
            assert!(read(body, true).is_err());
        }
        for (old, new) in [
            ("id=\"day_1\"", "id=\"day_0\""),
            (
                "Low Clouds (% Sky Obscured)",
                "High Clouds (% Sky Obscured)",
            ),
            (
                "<ul>              <li class=\"fc_cl_25\">",
                "<ul><ul></ul><li>",
            ),
            ("fc_detail_label", "unlabelled"),
            ("fc_detail_row", "unknown"),
        ] {
            let html = PAGE.replacen(old, new, 1);
            assert!(html != PAGE);
            let result = read(html.as_bytes(), true).and_then(|page| {
                for day in page.days {
                    day?;
                }
                Ok(())
            });
            assert!(result.is_err(), "accepted {old} -> {new}");
        }
    }

    #[test]
    fn supplemental_first_row_does_not_determine_hour_count() {
        let marker = r#"<div class="fc_detail_row">"#;
        let extra = r#"<div class="fc_detail_row"><span class="fc_detail_label">Summary</span><ul><li>Daily note</li></ul></div>"#;
        let html = PAGE.replacen(marker, &format!("{extra}{marker}"), 1);
        assert_ne!(html, PAGE);
        let page = read(html.as_bytes(), true).unwrap();
        assert_eq!(page.first_hour, Some(16));
        assert!(page.days.iter().all(Result::is_ok));
    }

    #[test]
    fn rolling_hours_reject_gaps_and_duplicate_labels() {
        let html = PAGE.replacen("</span> 17 <span>", "</span> 16 <span>", 1);
        assert_ne!(html, PAGE);
        assert!(read(html.as_bytes(), true).is_err());
    }
}
