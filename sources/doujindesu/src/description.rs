use std::sync::LazyLock;

use regex::Regex;

use crate::dto::MangaItem;
use crate::html::{document_text, inner_html, unescape_entities};

pub(crate) static ASCII_WHITESPACE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"[\t\n\x0B\f\r ]+").ok());
static BREAK: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)<br[\t\n\x0B\f\r]*/?>").ok());
static SYNOPSIS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?i)^[\t\n\x0B\f\r ]*(?:sinopsis|synopsis)[\t\n\x0B\f\r ]*:?[\t\n\x0B\f\r ]*").ok()
});
static CHAPTER_LIST: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^[0-9]+(?:-[0-9]+)?\.[\t\n\x0B\f\r ]*.+$").ok());

pub(crate) fn split_whitespace(value: &str) -> Vec<&str> {
    ASCII_WHITESPACE.as_ref().map_or_else(
        || value.split_ascii_whitespace().collect(),
        |re| re.split(value).collect(),
    )
}

pub(crate) fn build_description(item: &MangaItem, is_manhwa: bool) -> String {
    let mut out = String::new();
    match cleaned_lines(item.description.as_deref()) {
        Some(lines) => {
            let is_chapter_list = CHAPTER_LIST
                .as_ref()
                .is_some_and(|re| lines.first().is_some_and(|line| re.is_match(line)));
            out.push_str(if is_chapter_list {
                "\n\n**Daftar Chapter:**\n"
            } else {
                "\n\n**Sinopsis:**\n"
            });
            out.push_str(&lines.join(if is_chapter_list { "\n" } else { "\n\n" }));
        }
        None => out.push_str("\n\nTidak ada deskripsi yang tersedia bosque"),
    }
    if !is_manhwa {
        let mut chars = item.kind.chars();
        out.push_str("\n\n**Tipe:** ");
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
        }
        out.push_str(chars.as_str());
    }
    out.trim().to_owned()
}

fn cleaned_lines(description: Option<&str>) -> Option<Vec<String>> {
    let raw = description.filter(|text| !text.trim().is_empty())?;
    let markup = unescape_entities(raw);
    let html = inner_html(&markup, ".rich-text-content");
    let with_breaks = BREAK
        .as_ref()
        .map_or(markup, |re| re.replace_all(&html, "%%BR%%").into_owned());
    let text = document_text(&with_breaks);
    let mut lines: Vec<String> = Vec::new();
    for line in text.split("%%BR%%") {
        let mut clean = split_whitespace(line).join(" ");
        clean = clean.trim().to_owned();
        if clean.is_empty() {
            continue;
        }
        let lower = clean.to_ascii_lowercase();
        let download = [lower.find("download batch"), lower.find("download volume")]
            .into_iter()
            .flatten()
            .min();
        if let Some(index) = download {
            clean = clean[..index].trim().to_owned();
        }
        if !clean.is_empty() {
            let stripped = SYNOPSIS
                .as_ref()
                .map_or_else(|| clean.clone(), |re| re.replace(&clean, "").into_owned());
            lines.push(stripped.trim().to_owned());
        }
        if download.is_some() {
            break;
        }
    }
    let kept: Vec<String> = lines
        .into_iter()
        .filter(|line| !line.trim().is_empty())
        .collect();
    (!kept.is_empty()).then_some(kept)
}
