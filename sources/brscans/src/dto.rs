use chrono::DateTime;
use ext_common::api::{SChapter, SManga};
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct ManhwaPageDto {
    pub next: Option<String>,
    pub results: Vec<ManhwaDto>,
}

#[derive(Deserialize)]
pub(crate) struct ManhwaDto {
    id: i64,
    title: String,
    description: Option<String>,
    #[serde(rename = "original_title")]
    original_title: Option<String>,
    status: Option<String>,
    thumbnail: Option<ImagesDto>,
    #[serde(default)]
    pub chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    id: i64,
    title: String,
    #[serde(rename = "created_at")]
    created_at: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterPagesDto {
    pub pages: Vec<PageDto>,
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    images: ImagesDto,
}

#[derive(Deserialize, Clone, Default)]
pub(crate) struct ImagesDto {
    original: Option<String>,
    translated: Option<String>,
    raw: Option<String>,
}

#[derive(Clone, Copy)]
pub(crate) enum Variant {
    Translated,
    Original,
    Raw,
}

impl Variant {
    pub(crate) const ALL: [Self; 3] = [Self::Translated, Self::Original, Self::Raw];

    pub(crate) fn from_key(key: &str) -> Option<Self> {
        match key {
            "translated" => Some(Self::Translated),
            "original" => Some(Self::Original),
            "raw" => Some(Self::Raw),
            _ => None,
        }
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Translated => "translated",
            Self::Original => "original",
            Self::Raw => "raw",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Translated => "Português",
            Self::Original => "Original",
            Self::Raw => "Sem texto",
        }
    }
}

impl ImagesDto {
    fn url(&self, variant: Variant) -> Option<String> {
        let selected = match variant {
            Variant::Translated => &self.translated,
            Variant::Original => &self.original,
            Variant::Raw => &self.raw,
        };
        selected
            .clone()
            .or_else(|| self.original.clone())
            .filter(|url| !url.is_empty())
    }
}

impl ManhwaDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/manga/{}", self.id),
            title: Some(self.title.clone()),
            alt_titles: self
                .original_title
                .iter()
                .filter(|s| !same_text(s, &self.title))
                .cloned()
                .collect(),
            description: build_description(
                self.description.as_deref(),
                self.original_title.as_deref(),
                &self.title,
            ),
            status: match self.status.as_deref() {
                Some("ongoing") => 1,
                Some("completed") => 2,
                _ => 0,
            },
            thumbnail_url: self
                .thumbnail
                .as_ref()
                .and_then(|images| images.original.clone())
                .filter(|url| !url.is_empty()),
            ..SManga::default()
        }
    }
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self, manga_url: &str, variant: Variant) -> SChapter {
        SChapter {
            url: format!("{manga_url}/chapter/{}?variant={}", self.id, variant.key()),
            name: self.title.clone(),
            chapter_number: -1.0,
            scanlators: vec![variant.label().to_owned()],
            scanlator: Some(variant.label().to_owned()),
            date_upload: self.created_at.as_deref().map_or(0, parse_instant),
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }
}

impl PageDto {
    pub(crate) fn image_url(&self, variant: Variant) -> Option<String> {
        self.images.url(variant)
    }
}

fn parse_instant(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

fn build_description(
    description: Option<&str>,
    original_title: Option<&str>,
    title: &str,
) -> Option<String> {
    let mut sections = Vec::new();
    if let Some(text) = description.map(str::trim).filter(|text| !text.is_empty()) {
        sections.push(escape_markdown(text));
    }
    if let Some(original) = original_title.filter(|original| !same_text(original, title))
        && !original.trim().is_empty()
    {
        sections.push(format!(
            "**{}:** {}",
            escape_markdown("Título original"),
            escape_markdown(original.trim())
        ));
    }
    let joined = sections.join("\n\n");
    (!joined.is_empty()).then_some(joined)
}

fn same_text(left: &str, right: &str) -> bool {
    left.to_lowercase() == right.to_lowercase()
}

fn escape_markdown(text: &str) -> String {
    let no_indent = strip_line_indent(text);
    let inline = escape_inline(&no_indent);
    let block = escape_block_starts(&inline);
    escape_backticks(&block)
}

fn strip_line_indent(text: &str) -> String {
    text.split('\n')
        .map(|line| line.trim_start_matches([' ', '\t']))
        .collect::<Vec<_>>()
        .join("\n")
}

fn escape_inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn escape_block_starts(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        if let Some(position) = block_marker_position(line) {
            out.push_str(&line[..position]);
            out.push('\\');
            out.push_str(&line[position..]);
        } else {
            out.push_str(line);
        }
    }
    out
}

fn block_marker_position(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    if matches!(bytes.first(), Some(b'>')) {
        return Some(0);
    }
    if matches!(bytes.first(), Some(b'#')) {
        let hashes = bytes.iter().take_while(|byte| **byte == b'#').count();
        if hashes <= 6 && is_ascii_space_or_end(bytes, hashes) {
            return Some(0);
        }
    }
    if matches!(bytes.first(), Some(b'-' | b'+')) && is_ascii_space_or_end(bytes, 1) {
        return Some(0);
    }
    if line.starts_with("~~~") {
        return Some(0);
    }
    if let Some(first) = bytes.first()
        && b"-=:|~".contains(first)
        && bytes
            .get(1..)?
            .iter()
            .all(|byte| b"-=:|~ \t".contains(byte))
    {
        return Some(0);
    }
    let digits = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if (1..=9).contains(&digits)
        && matches!(bytes.get(digits), Some(b'.' | b')'))
        && is_ascii_space_or_end(bytes, digits + 1)
    {
        return Some(digits);
    }
    None
}

fn is_ascii_space_or_end(bytes: &[u8], index: usize) -> bool {
    bytes
        .get(index)
        .is_none_or(|byte| matches!(byte, b' ' | b'\t' | 0x0b | 0x0c | b'\r'))
}

fn escape_backticks(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (index, ch) in chars.iter().enumerate() {
        if *ch == '`'
            && chars
                .get(index + 1..)
                .is_some_and(|rest| rest.contains(&'`'))
        {
            out.push('\\');
        }
        out.push(*ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptions_keep_text_and_append_the_original_title() {
        assert_eq!(
            build_description(Some("  Texto  "), Some("Original Title"), "Título"),
            Some("Texto\n\n**Título original:** Original Title".to_owned())
        );
        assert_eq!(build_description(None, None, "Título"), None);
        assert_eq!(
            build_description(Some("Texto"), Some("Título"), "título"),
            Some("Texto".to_owned())
        );
    }

    #[test]
    fn inline_and_block_markers_are_escaped() {
        assert_eq!(escape_markdown("*a* [b] <c>"), "\\*a\\* \\[b\\] \\<c>");
        assert_eq!(escape_markdown("# Heading"), "\\# Heading");
        assert_eq!(escape_markdown("- item"), "\\- item");
        assert_eq!(escape_markdown("  indented"), "indented");
        assert_eq!(escape_markdown("1. item"), "1\\. item");
        assert_eq!(escape_markdown("---"), "\\---");
        assert_eq!(escape_markdown("plain #1 text"), "plain #1 text");
    }

    #[test]
    fn pairing_backticks_are_escaped() {
        assert_eq!(escape_markdown("`code`"), "\\`code`");
        assert_eq!(escape_markdown("a ` lone"), "a ` lone");
    }

    #[test]
    fn variants_map_to_their_labels() {
        assert_eq!(
            Variant::from_key("raw").map(Variant::label),
            Some("Sem texto")
        );
        assert_eq!(Variant::from_key("nope").map(Variant::label), None);
    }

    #[test]
    fn images_fall_back_to_the_original() {
        let images = ImagesDto {
            original: Some("o".to_owned()),
            translated: None,
            raw: Some("r".to_owned()),
        };
        assert_eq!(images.url(Variant::Translated), Some("o".to_owned()));
        assert_eq!(images.url(Variant::Raw), Some("r".to_owned()));
    }
}
