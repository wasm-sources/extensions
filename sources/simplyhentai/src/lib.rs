mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;

use crate::markdown::MarkdownBuilder;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const API_URL: &str = "https://api.simply-hentai.com/v3";
const BASE_URL: &str = "https://www.simply-hentai.com";
const PREF_BLACKLIST: &str = "blacklist";
const SORT_ORDERS: &[&str] = &["", "upload-date", "popularity"];

#[derive(Deserialize)]
struct ShList<T> {
    pagination: ShPagination,
    data: T,
}

#[derive(Deserialize)]
struct ShPagination {
    next: Option<i64>,
}

#[derive(Deserialize)]
struct ShTagList {
    albums: Vec<ShObject>,
}

#[derive(Deserialize)]
struct ShWrapper {
    object: ShObject,
}

#[derive(Deserialize)]
struct ShObject {
    preview: ShImage,
    series: ShTag,
    slug: String,
    title: String,
}

impl ShObject {
    fn to_s_manga(&self) -> SManga {
        SManga {
            url: format!("/{}/{}", self.series.slug, self.slug),
            title: Some(self.title.clone()),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            thumbnail_url: Some(self.preview.sizes.thumb.clone()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct ShImage {
    page_num: i32,
    sizes: ShSizes,
}

#[derive(Deserialize)]
struct ShSizes {
    full: String,
    thumb: String,
}

#[derive(Deserialize)]
struct ShTag {
    slug: String,
    title: String,
}

#[derive(Deserialize)]
struct ShAlbum {
    data: ShData,
}

#[derive(Deserialize)]
struct ShData {
    artists: Vec<ShTag>,
    characters: Vec<ShTag>,
    #[serde(rename = "created_at")]
    created_at: String,
    description: Option<String>,
    preview: ShImage,
    series: ShTag,
    slug: String,
    tags: Vec<ShTag>,
    title: String,
    translators: Vec<ShTag>,
}

impl ShData {
    fn path(&self) -> String {
        format!("/{}/{}", self.series.slug, self.slug)
    }

    fn to_s_manga(&self) -> SManga {
        let artist = join_titles(&self.artists);
        let mut builder = MarkdownBuilder::new();
        builder.description(self.description.as_deref());
        builder.field("Series", std::slice::from_ref(&self.series.title));
        let characters: Vec<String> = self
            .characters
            .iter()
            .map(|tag| tag.title.clone())
            .collect();
        builder.field("Characters", &characters);
        let mut extra_info = Vec::new();
        if !self.series.title.trim().is_empty() {
            extra_info.push(ext_common::api::ExtraInfo {
                label: "Series".to_owned(),
                value: self.series.title.clone(),
            });
        }
        let joined_chars: Vec<&str> = characters
            .iter()
            .map(String::as_str)
            .filter(|value| !value.trim().is_empty())
            .collect();
        if !joined_chars.is_empty() {
            extra_info.push(ext_common::api::ExtraInfo {
                label: "Characters".to_owned(),
                value: joined_chars.join(", "),
            });
        }
        SManga {
            url: self.path(),
            title: Some(self.title.clone()),
            artist: artist.clone(),
            author: artist,
            description: builder.build(),
            extra_info,
            genre: join_titles(&self.tags),
            status: 0,
            thumbnail_url: Some(self.preview.sizes.thumb.clone()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct ShAlbumPages {
    data: ShPagesData,
}

#[derive(Deserialize)]
struct ShPagesData {
    pages: Vec<ShImage>,
}

pub struct Simplyhentai {
    info: SourceInfo,
    lang_name: &'static str,
    net: Net,
    blacklist: Mutex<String>,
}

impl Simplyhentai {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let (id, lang_name) = match lang {
            "de" => (5_791_709_100_642_569_951, "german"),
            "en" => (298_934_354_390_867_671, "english"),
            "es" => (666_623_320_329_622_877, "spanish"),
            "fr" => (4_451_316_190_554_848_827, "french"),
            "it" => (9_142_653_224_816_805_805, "italian"),
            "ja" => (752_674_984_993_743_406, "japanese"),
            "ko" => (5_425_671_014_693_930_239, "korean"),
            "pl" => (2_725_673_328_914_321_866, "polish"),
            "ru" => (5_942_590_313_591_365_439, "russian"),
            "zh" => (6_411_097_384_584_116_028, "chinese"),
            _ => (0, "english"),
        };
        Self {
            info: SourceInfo {
                id,
                name: "Simply Hentai".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Simply Hentai ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            lang_name,
            net,
            blacklist: Mutex::new(String::new()),
        }
    }

    fn blacklist(&self) -> String {
        self.blacklist
            .lock()
            .map_or_else(|_| String::new(), |value| value.clone())
    }

    async fn parse_json<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
    ) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid JSON: {error}")))
    }

    async fn language_list(
        &self,
        page: i32,
        sort: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let mut url = format!(
            "{API_URL}/tag/{}?type=language&page={page}",
            encode_query(self.lang_name)
        );
        if let Some(sort) = sort {
            url.push_str("&sort=");
            url.push_str(&encode_query(sort));
        }
        let list: ShList<ShTagList> = self.parse_json(&url).await?;
        Ok(MangasPage {
            mangas: list.data.albums.iter().map(ShObject::to_s_manga).collect(),
            has_next_page: list.pagination.next.is_some(),
        })
    }

    fn search_url(&self, page: i32, query: &str, filters: &[FilterChange]) -> String {
        let language = capitalize(self.lang_name);
        let mut url = format!(
            "{API_URL}/search/complex?query={}&page={page}&blacklist={}&filter%5Blanguage%5D%5B0%5D={}",
            encode_query(query),
            encode_query(&self.blacklist()),
            encode_query(&language)
        );
        let state = filter_change(filters, 0)
            .and_then(|change| change.select_state)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(0);
        let sort = SORT_ORDERS.get(state).copied().unwrap_or_default();
        url.push_str("&sort=");
        url.push_str(&encode_query(sort));
        if let Some(text) =
            filter_change(filters, 1).and_then(|change| change.text_state.as_deref())
            && !text.trim().is_empty()
        {
            url.push_str("&filter%5Bseries_title%5D%5B0%5D=");
            url.push_str(&encode_query(text));
        }
        for (position, field) in [
            (3, "tags"),
            (5, "artists"),
            (7, "translators"),
            (9, "characters"),
        ] {
            push_filter_values(
                &mut url,
                field,
                filter_change(filters, position).and_then(|change| change.text_state.as_deref()),
            );
        }
        url
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn filter_change(filters: &[FilterChange], position: i32) -> Option<&FilterChange> {
    filters.iter().find(|change| change.position == position)
}

fn push_filter_values(url: &mut String, field: &str, state: Option<&str>) {
    let Some(state) = state else {
        return;
    };
    if state.trim().is_empty() {
        return;
    }
    for (index, value) in state.split(',').enumerate() {
        url.push_str("&filter%5B");
        url.push_str(field);
        url.push_str("%5D%5B");
        url.push_str(&index.to_string());
        url.push_str("%5D=");
        url.push_str(&encode_query(value.trim()));
    }
}

fn join_titles(tags: &[ShTag]) -> Option<String> {
    let joined = tags
        .iter()
        .map(|tag| tag.title.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    (!joined.is_empty()).then_some(joined)
}

fn capitalize(value: &str) -> String {
    let mut characters = value.chars();
    match characters.next() {
        Some(first) => first.to_uppercase().collect::<String>() + characters.as_str(),
        None => String::new(),
    }
}

fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            let _formatted = std::fmt::Write::write_fmt(&mut out, format_args!("{byte:02X}"));
        }
    }
    out
}

fn manga_slug(url: &str) -> Result<&str, SourceError> {
    url.split('/')
        .nth(2)
        .ok_or_else(|| SourceError::Other(format!("manga url {url} has no album slug")))
}

#[async_trait]
impl Source for Simplyhentai {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sort by".to_owned(),
                values: ["Relevance", "Upload Date", "Popularity"]
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Text {
                name: "Series".to_owned(),
                default: String::new(),
            },
            Filter::Header {
                name: "Separate multiple tags with commas (,)".to_owned(),
            },
            Filter::Text {
                name: "Tags".to_owned(),
                default: String::new(),
            },
            Filter::Header {
                name: "Separate multiple artists with commas (,)".to_owned(),
            },
            Filter::Text {
                name: "Artists".to_owned(),
                default: String::new(),
            },
            Filter::Header {
                name: "Separate multiple translators with commas (,)".to_owned(),
            },
            Filter::Text {
                name: "Translators".to_owned(),
                default: String::new(),
            },
            Filter::Header {
                name: "Separate multiple characters with commas (,)".to_owned(),
            },
            Filter::Text {
                name: "Characters".to_owned(),
                default: String::new(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::EditTextPreference {
            key: Some(PREF_BLACKLIST.to_owned()),
            title: Some("Blacklist".to_owned()),
            summary: Some("Separate multiple tags with commas (,)".to_owned()),
            visible: true,
            enabled: true,
            current_value: None,
            default: None,
            dialog_title: None,
            dialog_message: None,
            text: None,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(text) = value
            && let Ok(mut blacklist) = self.blacklist.lock()
        {
            *blacklist = text;
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.language_list(page, None).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.language_list(page, Some("newest")).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = self.search_url(page, query, filters);
        let list: ShList<Vec<ShWrapper>> = self.parse_json(&url).await?;
        Ok(MangasPage {
            mangas: list
                .data
                .iter()
                .map(|wrapper| wrapper.object.to_s_manga())
                .collect(),
            has_next_page: list.pagination.next.is_some(),
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let album: ShAlbum = self
            .parse_json(&format!(
                "{API_URL}/manga/{}",
                encode_query(manga_slug(&manga.url)?)
            ))
            .await?;
        let mut details = album.data.to_s_manga();
        details.initialized = true;
        let chapter = SChapter {
            url: format!("{}/all-pages", album.data.path()),
            name: "Chapter".to_owned(),
            chapter_number: -1.0,
            scanlator: Some(join_titles(&album.data.translators).unwrap_or_default()),
            date_upload: DateTime::parse_from_rfc3339(&album.data.created_at)
                .map_or(0, |date| date.timestamp_millis()),
            memo: Map::new(),
            ..Default::default()
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let album: ShAlbumPages = self
            .parse_json(&format!(
                "{API_URL}/manga/{}/pages",
                encode_query(manga_slug(&chapter.url)?)
            ))
            .await?;
        Ok(album
            .data
            .pages
            .iter()
            .map(|image| Page {
                index: image.page_num,
                url: String::new(),
                image_url: Some(image.sizes.full.clone()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("page has no image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capitalizes_the_language_name() {
        assert_eq!(capitalize("german"), "German");
        assert_eq!(capitalize(""), "");
    }

    #[test]
    fn builds_the_search_url_in_parameter_order() {
        let source = Simplyhentai::new("de", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(
            source.search_url(1, "love", &[]),
            "https://api.simply-hentai.com/v3/search/complex?query=love&page=1&blacklist=&filter%5Blanguage%5D%5B0%5D=German&sort="
        );
    }

    #[test]
    fn appends_each_filter_value() {
        assert_eq!(
            source_tags("a, b"),
            "&filter%5Btags%5D%5B0%5D=a&filter%5Btags%5D%5B1%5D=b"
        );
    }

    fn source_tags(state: &str) -> String {
        let mut url = String::new();
        push_filter_values(&mut url, "tags", Some(state));
        url
    }

    #[test]
    fn parses_album_pages_by_page_number() {
        let album: ShAlbumPages = serde_json::from_str(
            r#"{"data":{"pages":[{"page_num":2,"sizes":{"full":"https://x/2.png","thumb":"t"}}]}}"#,
        )
        .unwrap();
        assert_eq!(album.data.pages.first().unwrap().page_num, 2);
        assert_eq!(
            album.data.pages.first().unwrap().sizes.full,
            "https://x/2.png"
        );
    }
}
