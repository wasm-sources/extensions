use chrono::{NaiveDate, NaiveTime};
use ext_common::api::{MangasPage, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::Map;
use url::form_urlencoded::byte_serialize;

const IMAGE_URL: &str = "https://i.eahentai.com/file/ea-gallery/";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AlbumList {
    items: Vec<Album>,
    total_pages: i32,
}

impl AlbumList {
    pub(crate) fn into_mangas_page(self, page: i32) -> MangasPage {
        MangasPage {
            mangas: self.items.into_iter().map(Album::into_manga).collect(),
            has_next_page: page < self.total_pages,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Album {
    #[serde(rename = "albumID")]
    id: i32,
    pub add_dt: String,
    thumbnail_uri: String,
    title: String,
    tags: Option<String>,
    characters: Option<String>,
    from: Option<String>,
    author: Option<String>,
    #[serde(rename = "albumType")]
    category: Option<String>,
    ai_description: Option<String>,
    #[serde(default)]
    pub images: Vec<Image>,
}

impl Album {
    pub(crate) fn into_manga(self) -> SManga {
        self.basic()
    }

    fn basic(&self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.title.trim().to_owned()),
            thumbnail_url: Some(image_url(&self.thumbnail_uri)),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }

    pub(crate) fn into_details(self) -> SManga {
        let mut manga = self.basic();
        manga.author = nonempty(
            split_values(self.author.as_deref())
                .collect::<Vec<_>>()
                .join(", "),
        );
        let genres =
            split_values(self.category.as_deref()).chain(split_values(self.tags.as_deref()));
        manga.genre = nonempty(genres.collect::<Vec<_>>().join(", "));
        manga.extra_info = [
            (
                "Parodies",
                Some(
                    split_values(self.from.as_deref())
                        .collect::<Vec<_>>()
                        .join(", "),
                ),
            ),
            (
                "Characters",
                Some(
                    split_values(self.characters.as_deref())
                        .collect::<Vec<_>>()
                        .join(", "),
                ),
            ),
        ]
        .into_iter()
        .filter_map(|(label, value)| {
            Some(ext_common::api::ExtraInfo {
                label: label.into(),
                value: value.filter(|v| !v.trim().is_empty())?,
            })
        })
        .collect();
        manga.description = self.description();
        manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
        manga.initialized = true;
        manga
    }

    fn description(&self) -> Option<String> {
        let text = self.ai_description.as_deref().unwrap_or_default().trim();
        let mut sections = Vec::new();
        if !text.is_empty() {
            sections.push(escape_markdown(text));
        }

        let fields = [
            ("Parodies", self.from.as_deref()),
            ("Characters", self.characters.as_deref()),
        ]
        .into_iter()
        .filter_map(|(label, value)| {
            let value = split_values(value).collect::<Vec<_>>().join(", ");
            nonempty(value).map(|value| format!("**{label}:** {}", escape_markdown(&value)))
        })
        .collect::<Vec<_>>();
        if !fields.is_empty() {
            sections.push(fields.join(" · "));
        }
        nonempty(sections.join("\n\n"))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Image {
    pub image_uri: String,
    pub sort: i32,
}

fn nonempty(value: String) -> Option<String> {
    (!value.is_empty()).then_some(value)
}

fn split_values(value: Option<&str>) -> impl Iterator<Item = &str> {
    value
        .unwrap_or_default()
        .split('|')
        .map(str::trim)
        .filter(|part| !part.is_empty())
}

pub(crate) fn image_url(uri: &str) -> String {
    let path = uri
        .split('/')
        .map(|part| byte_serialize(part.as_bytes()).collect::<String>())
        .collect::<Vec<_>>()
        .join("/");
    format!("{IMAGE_URL}{path}")
}

pub(crate) fn parse_date(value: &str) -> i64 {
    let Some((date, time)) = value.split_once(['T', 't']) else {
        return 0;
    };
    let date = NaiveDate::parse_from_str(date, "%Y-%m-%d");
    let time = NaiveTime::parse_from_str(time, "%H:%M:%S%.f")
        .or_else(|_| NaiveTime::parse_from_str(time, "%H:%M"));
    match (date, time) {
        (Ok(date), Ok(time)) => date.and_time(time).and_utc().timestamp_millis(),
        _ => 0,
    }
}

fn escape_markdown(text: &str) -> String {
    const LINE_ENDINGS: [char; 5] = ['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'];
    let last_backtick = text.rfind('`');
    let mut escaped = String::with_capacity(text.len());
    let mut offset = 0;
    for line in text.split_inclusive(LINE_ENDINGS) {
        let line_text = line.trim_end_matches(LINE_ENDINGS);
        let content = line_text.trim_start_matches([' ', '\t']);
        let start = offset + line_text.len() - content.len();
        let block_marker = block_marker(content);
        for (index, ch) in content.char_indices() {
            if Some(index) == block_marker
                || matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<')
                || (ch == '`' && last_backtick.is_some_and(|last| start + index < last))
            {
                escaped.push('\\');
            }
            escaped.push(ch);
        }
        escaped.push_str(&line[line_text.len()..]);
        offset += line.len();
    }
    escaped
}

fn block_marker(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let first = *bytes.first()?;
    let followed_by_space =
        |index: usize| matches!(bytes.get(index), None | Some(b' ' | b'\t' | 0x0B | 0x0C));
    let hashes = bytes.iter().take_while(|&&byte| byte == b'#').count();
    let delimiter = |byte| matches!(byte, b'-' | b'=' | b':' | b'|' | b'~');
    if first == b'>'
        || ((1..=6).contains(&hashes) && followed_by_space(hashes))
        || (matches!(first, b'-' | b'+') && followed_by_space(1))
        || line.starts_with("~~~")
        || (delimiter(first)
            && bytes
                .iter()
                .all(|&byte| delimiter(byte) || matches!(byte, b' ' | b'\t')))
    {
        return Some(0);
    }

    let digits = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    ((1..=9).contains(&digits)
        && matches!(bytes.get(digits), Some(b'.' | b')'))
        && followed_by_space(digits + 1))
    .then_some(digits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_url_form_encodes_each_segment() {
        assert_eq!(
            image_url("folder/[Café + art]/*~.png"),
            "https://i.eahentai.com/file/ea-gallery/folder/%5BCaf%C3%A9+%2B+art%5D/*%7E.png"
        );
    }

    #[test]
    fn date_is_local_iso_time_interpreted_as_utc() {
        assert_eq!(parse_date("1970-01-01T00:00:01.234567"), 1_234);
        assert_eq!(parse_date("1970-01-01t00:02"), 120_000);
        assert_eq!(parse_date("1970-01-01T00:02:00Z"), 0);
    }

    #[test]
    fn escapes_markdown_markers_and_paired_backticks() {
        assert_eq!(
            escape_markdown("  # Heading\r\n2) [tag] `one\n`two"),
            "\\# Heading\r\n2\\) \\[tag\\] \\`one\n`two"
        );
    }
}
