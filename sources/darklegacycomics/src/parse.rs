use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{SChapter, SourceError};
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::Map;

pub(crate) fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn abs_url(base: &url::Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn parse_archive_date(text: &str) -> i64 {
    if text == "Sep 20" {
        return SEP_20_WITHOUT_YEAR;
    }
    NaiveDate::parse_from_str(text, "%B %d, %Y")
        .or_else(|_| NaiveDate::parse_from_str(text, "%b %d, %Y"))
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |date| date.timestamp_millis())
}

const SEP_20_WITHOUT_YEAR: i64 = 1_442_696_400_000;

pub(crate) fn parse_specials() -> Vec<SChapter> {
    SPECIALS
        .iter()
        .rev()
        .map(|(number, name)| SChapter {
            url: format!("/specials/{number}"),
            name: (*name).to_owned(),
            chapter_number: number.to_string().parse().unwrap_or(-1.0),
            date_upload: SPECIALS_DATE,
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        })
        .collect()
}

const SPECIALS: &[(i32, &str)] = &[(1, "Looking For Group"), (2, "Rover"), (3, "Fan Comic")];
const SPECIALS_DATE: i64 = 1_399_926_480_000;

pub(crate) fn parse_archive(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = parse_selector(".archive_link")?;
    let index_sel = parse_selector(".index")?;
    let date_sel = parse_selector(".date")?;
    let name_sel = parse_selector(".name")?;
    let characters_sel = parse_selector(".characters")?;
    let mut chapters = Vec::new();
    for link in doc.select(&link_sel) {
        let index = link
            .select(&index_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing archive index".to_owned()))?;
        let date = link
            .select(&date_sel)
            .next()
            .map(own_text)
            .ok_or_else(|| SourceError::Other("missing archive date".to_owned()))?;
        let name = link
            .select(&name_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing archive name".to_owned()))?;
        let characters = link
            .select(&characters_sel)
            .map(jsoup_text)
            .collect::<Vec<_>>();
        let number: f32 = index.parse().map_err(|error| {
            SourceError::Other(format!("invalid archive index {index}: {error}"))
        })?;
        chapters.push(SChapter {
            url: format!("/{index}"),
            name: format!("#{index}: {name}"),
            chapter_number: number,
            date_upload: parse_archive_date(&date),
            scanlator: Some(characters.join(" ").replace(' ', ", ")),
            memo: Map::new(),
            ..Default::default()
        });
    }
    let mut seen = std::collections::HashSet::new();
    let mut unique: Vec<SChapter> = chapters
        .into_iter()
        .filter(|chapter| seen.insert(chapter.url.clone()))
        .collect();
    unique.sort_by(|left, right| right.chapter_number.total_cmp(&left.chapter_number));
    Ok(unique)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_come_from_title_case_months_with_or_without_an_abbreviation() {
        assert_ne!(parse_archive_date("February 5, 2006"), 0);
        assert_eq!(
            parse_archive_date("February 5, 2006"),
            parse_archive_date("Feb 5, 2006")
        );
        assert_eq!(parse_archive_date("Sep 20"), 1_442_696_400_000);
        assert_eq!(parse_archive_date("garbage"), 0);
    }

    #[test]
    fn archive_links_become_numbered_chapters() {
        let html = r#"
            <div class="archive_link">
              <span class="index">7</span>
              <span class="name">Title Seven </span>
              <span class="date">Feb 7, 2006<span class="bp"> b</span></span>
              <span class="characters">Gigz Keydar</span>
            </div>
        "#;
        let doc = Html::parse_document(html);
        let chapters = parse_archive(&doc).unwrap();
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().url, "/7");
        assert_eq!(chapters.first().unwrap().name, "#7: Title Seven");
        assert_eq!(
            chapters.first().unwrap().scanlator.as_deref(),
            Some("Gigz, Keydar")
        );
        assert_eq!(chapters.first().unwrap().chapter_number, 7.0);
    }

    #[test]
    fn duplicate_archive_rows_are_dropped() {
        let row = r#"<div class="archive_link"><span class="index">1</span><span class="name">A</span><span class="date">Feb 5, 2006</span><span class="characters">X</span></div>"#;
        let doc = Html::parse_document(&format!(
            "{row}{row}<div class=\"archive_link\"><span class=\"index\">2</span><span class=\"name\">B</span><span class=\"date\">Feb 6, 2006</span><span class=\"characters\">Y</span></div>"
        ));
        let chapters = parse_archive(&doc).unwrap();
        let numbers: Vec<f32> = chapters.iter().map(|c| c.chapter_number).collect();
        assert_eq!(numbers, [2.0, 1.0]);
    }

    #[test]
    fn specials_are_listed_newest_first() {
        let chapters = parse_specials();
        let names: Vec<&str> = chapters.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Fan Comic", "Rover", "Looking For Group"]);
        assert_eq!(chapters.first().unwrap().url, "/specials/3");
    }
}
