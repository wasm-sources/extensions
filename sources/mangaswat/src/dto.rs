use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::Map;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
pub(crate) struct MangaListDto {
    pub results: Vec<MangaDto>,
    #[serde(default)]
    pub next: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(default, rename = "serie_id")]
    pub serie_id: Option<i64>,
    pub title: String,
    pub poster: PosterDto,
}

#[derive(Deserialize)]
pub(crate) struct MangaDetailsDto {
    pub id: i64,
    pub title: String,
    pub poster: PosterDto,
    #[serde(default)]
    pub alternative: Option<String>,
    #[serde(default, rename = "type")]
    pub kind: Option<AttributesDto>,
    #[serde(default)]
    pub genres: Vec<AttributesDto>,
    #[serde(default)]
    pub story: Option<String>,
    #[serde(default)]
    pub author: Option<AttributesDto>,
    #[serde(default)]
    pub artist: Option<AttributesDto>,
    #[serde(default)]
    pub status: Option<StatusDto>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterListDto {
    pub results: Vec<ChapterDto>,
    #[serde(default)]
    pub next: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct PageListDto {
    pub serie: SerieRefDto,
    #[serde(default)]
    pub images: Vec<PageDto>,
}

#[derive(Deserialize)]
pub(crate) struct SerieRefDto {
    pub id: i64,
}

#[derive(Deserialize)]
pub(crate) struct PosterDto {
    pub medium: String,
}

#[derive(Deserialize)]
pub(crate) struct StatusDto {
    pub id: i32,
}

#[derive(Deserialize)]
pub(crate) struct AttributesDto {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    pub id: i64,
    #[serde(default)]
    pub slug: String,
    pub chapter: String,
    #[serde(rename = "created_at")]
    pub created_at: String,
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    pub image: String,
    pub order: i32,
}

#[derive(Clone, Deserialize)]
pub(crate) struct GenreDto {
    pub id: i64,
    pub name: String,
}

impl MangaDto {
    pub(crate) fn to_smanga(&self) -> Option<SManga> {
        let id = self.id.or(self.serie_id)?;
        Some(SManga {
            url: id.to_string(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(to_app_host(&self.poster.medium)),
            ..SManga::default()
        })
    }
}

impl MangaDetailsDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        let mut genre: Vec<&str> = Vec::new();
        if let Some(kind) = self.kind.as_ref() {
            genre.push(kind.name.as_str());
        }
        genre.extend(self.genres.iter().map(|genre| genre.name.as_str()));
        SManga {
            url: self.id.to_string(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(to_app_host(&self.poster.medium)),
            alt_titles: self
                .alternative
                .as_deref()
                .into_iter()
                .flat_map(|v| v.split('|').map(str::to_owned))
                .collect(),
            description: build_description(self.story.as_deref(), self.alternative.as_deref()),
            genre: Some(genre.join(", ")),
            author: self.author.as_ref().map(|author| author.name.clone()),
            artist: self.artist.as_ref().map(|artist| artist.name.clone()),
            status: status_code(self.status.as_ref().map(|status| status.id)),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

impl ChapterDto {
    pub(crate) fn to_schapter(&self) -> SChapter {
        SChapter {
            url: format!("/chapters/{}/{}/", self.id, self.slug),
            name: self.chapter.clone(),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: parse_instant(&self.created_at),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[must_use]
pub(crate) fn http_url(value: &str) -> Option<url::Url> {
    let url = url::Url::parse(value.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[must_use]
pub(crate) fn to_app_host(url: &str) -> String {
    const APP_HOST: &str = "appswat.com";
    let Ok(mut parsed) = url::Url::parse(url) else {
        return url.to_owned();
    };
    if parsed.set_host(Some(APP_HOST)).is_err() {
        return url.to_owned();
    }
    parsed.to_string()
}

fn status_code(id: Option<i32>) -> i32 {
    match id {
        Some(79) => STATUS_ONGOING,
        Some(80) => STATUS_COMPLETED,
        Some(81) => STATUS_ON_HIATUS,
        _ => STATUS_UNKNOWN,
    }
}

fn parse_instant(value: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(value).map_or(0, |date| date.timestamp_millis())
}

fn build_description(story: Option<&str>, alternative: Option<&str>) -> Option<String> {
    let mut sections: Vec<String> = Vec::new();
    if let Some(text) = story.map(str::trim).filter(|text| !text.is_empty()) {
        sections.push(escape_markdown(text));
    }
    let mut titles: Vec<String> = Vec::new();
    for title in alternative.unwrap_or_default().split('|').map(str::trim) {
        if title.is_empty() {
            continue;
        }
        let escaped = escape_markdown(title);
        if !titles.contains(&escaped) {
            titles.push(escaped);
        }
    }
    if !titles.is_empty() {
        let list = titles
            .iter()
            .map(|title| format!("- {title}"))
            .collect::<Vec<_>>()
            .join("\n");
        sections.push(format!("**Alternative Names:**\n{list}"));
    }
    (!sections.is_empty()).then(|| sections.join("\n\n"))
}

#[must_use]
pub(crate) fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        if matches!(character, '\\' | '*' | '_' | '[' | ']' | '<') {
            out.push('\\');
        }
        out.push(character);
    }
    escape_block_starts(&out)
}

fn escape_block_starts(text: &str) -> String {
    let mut lines = Vec::new();
    for line in text.split('\n') {
        let mut line = line.trim_start_matches([' ', '\t']).to_owned();
        if starts_block(&line) {
            line.insert(0, '\\');
        } else if let Some(position) = numbered_delimiter(&line) {
            line.insert(position, '\\');
        }
        lines.push(line);
    }
    escape_backticks(&lines.join("\n"))
}

fn starts_block(line: &str) -> bool {
    if line.starts_with('>') {
        return true;
    }
    let hashes = line
        .chars()
        .take_while(|character| *character == '#')
        .count();
    if (1..=6).contains(&hashes) && follows_space(&line[hashes..]) {
        return true;
    }
    if let Some(first) = line.chars().next()
        && matches!(first, '-' | '+' | '=' | ':' | '|' | '~')
    {
        if matches!(first, '-' | '+') {
            return follows_space(&line[1..]);
        }
        return line
            .chars()
            .all(|character| matches!(character, '-' | '=' | ':' | '|' | '~' | ' ' | '\t'));
    }
    false
}

fn numbered_delimiter(line: &str) -> Option<usize> {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if !(1..=9).contains(&digits) {
        return None;
    }
    let delimiter = line[digits..].chars().next()?;
    if !matches!(delimiter, '.' | ')') || !follows_space(&line[digits + 1..]) {
        return None;
    }
    Some(digits)
}

fn follows_space(rest: &str) -> bool {
    rest.chars().next().is_none_or(char::is_whitespace)
}

fn escape_backticks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find('`') {
        out.push_str(&rest[..index]);
        let after = &rest[index + 1..];
        if after.contains('`') {
            out.push('\\');
        }
        out.push('`');
        rest = after;
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_and_details_keep_the_api_urls() {
        let list: MangaListDto = serde_json::from_str(
            r#"{"results":[{"id":1624038,"title":"T","poster":{"medium":"https://meshmanga.com/v2/media/a.webp"}}],"next":null}"#,
        )
        .unwrap();
        let manga = list.results.first().unwrap().to_smanga().unwrap();
        assert_eq!(manga.url, "1624038");
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://appswat.com/v2/media/a.webp")
        );
        assert!(list.next.is_none());

        let details: MangaDetailsDto = serde_json::from_str(
            r#"{"id":7,"title":"T","poster":{"medium":"https://appswat.com/m/a.webp"},
                "type":{"id":131,"name":"مانهوا كوري"},"genres":[{"id":12,"name":"خيال"}],
                "author":{"id":1,"name":"A"},"status":{"id":81}}"#,
        )
        .unwrap();
        let manga = details.to_smanga();
        assert_eq!(manga.genre.as_deref(), Some("مانهوا كوري, خيال"));
        assert_eq!(manga.author.as_deref(), Some("A"));
        assert_eq!(manga.artist, None);
        assert_eq!(manga.status, STATUS_ON_HIATUS);
        assert_eq!(manga.description, None);
    }

    #[test]
    fn chapters_and_pages_map_fields() {
        let chapter: ChapterDto = serde_json::from_str(
            r#"{"id":1768766,"slug":"","chapter":"190 [S2 END]","created_at":"2026-11-22T14:44:31.699710Z"}"#,
        )
        .unwrap();
        let chapter = chapter.to_schapter();
        assert_eq!(chapter.url, "/chapters/1768766//");
        assert_eq!(chapter.name, "190 [S2 END]");
        assert_eq!(chapter.date_upload, 1_795_358_671_699);

        let page: PageDto = serde_json::from_str(
            r#"{"image":"https://meshmanga.com/v2/media/x/190%20%5BS2%20END%5D/0001.webp","order":1}"#,
        )
        .unwrap();
        assert_eq!(
            to_app_host(&page.image),
            "https://appswat.com/v2/media/x/190%20%5BS2%20END%5D/0001.webp"
        );
    }

    #[test]
    fn descriptions_escape_markdown_and_list_alternatives() {
        let description =
            build_description(Some("Story *with* symbols"), Some("Alt One| Alt Two "));
        assert_eq!(
            description.as_deref(),
            Some("Story \\*with\\* symbols\n\n**Alternative Names:**\n- Alt One\n- Alt Two")
        );
    }
}
