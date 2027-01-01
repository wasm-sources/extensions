mod proto;
mod rsc;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;

use crate::proto::{Field, fields, text};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manga-mee.jp";
const API_URL: &str = "https://prod2-android.manga-mee.jp/web/v1";
const SOURCE_ID: i64 = 5_152_016_637_336_953_348;
const HIDE_LOCKED_PREF: &str = "hide_locked";
const LOCK: &str = "🔒 ";

pub struct Mangamee {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    hide_locked: Mutex<bool>,
}

#[derive(Deserialize)]
struct RankingResponse {
    all: RankingData,
}

#[derive(Deserialize)]
struct RankingData {
    #[serde(default, rename = "rankingList")]
    ranking_list: Vec<RankingList>,
}

#[derive(Deserialize)]
struct RankingList {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    titles: Vec<MangaTitle>,
}

#[derive(Deserialize)]
struct LatestResponse {
    #[serde(rename = "titleGroup")]
    title_group: TitleGroup,
}

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(rename = "popularTitles")]
    popular_titles: TitleGroup,
}

#[derive(Deserialize)]
struct TitleGroup {
    #[serde(default)]
    titles: Vec<MangaTitle>,
}

#[derive(Deserialize)]
struct MangaTitle {
    id: i64,
    name: String,
    #[serde(default, rename = "largeImage")]
    large_image: Option<Thumbnail>,
}

#[derive(Deserialize)]
struct Thumbnail {
    #[serde(default)]
    src: Option<String>,
}

#[derive(Deserialize)]
struct ChapterResponse {
    #[serde(rename = "allEpisodes")]
    all_episodes: Episodes,
}

#[derive(Deserialize)]
struct Episodes {
    #[serde(default)]
    episodes: Vec<ChapterEntry>,
}

#[derive(Deserialize)]
struct ChapterEntry {
    id: i64,
    title: String,
    #[serde(default, rename = "isFree")]
    is_free: Option<bool>,
}

struct Detail {
    title: Option<DetailTitle>,
    tags: Vec<String>,
    pages: Vec<PageEntry>,
}

#[derive(Default)]
struct DetailTitle {
    name: String,
    description_text: Option<String>,
    mangaka: Option<String>,
    thumbnail: Option<String>,
    kana_name: Option<String>,
}

struct PageEntry {
    image_url: String,
    key: String,
}

fn missing(message: &str) -> SourceError {
    SourceError::Other(message.to_owned())
}

fn parse_title(bytes: &[u8]) -> Result<DetailTitle, SourceError> {
    let mut title = DetailTitle::default();
    for (number, value) in fields(bytes)? {
        match number {
            2 => title.name = text(&value).unwrap_or_default(),
            4 => title.description_text = text(&value),
            6 => title.mangaka = text(&value),
            9 => title.thumbnail = text(&value),
            17 => title.kana_name = text(&value),
            _ => {}
        }
    }
    Ok(title)
}

fn parse_pages(bytes: &[u8]) -> Result<Option<PageEntry>, SourceError> {
    for (number, value) in fields(bytes)? {
        if number != 1 {
            continue;
        }
        let Field::Bytes(inner) = value else {
            continue;
        };
        let mut image_url = String::new();
        let mut key = String::new();
        for (inner_number, inner_value) in fields(inner)? {
            match inner_number {
                2 => image_url = text(&inner_value).unwrap_or_default(),
                7 => key = text(&inner_value).unwrap_or_default(),
                _ => {}
            }
        }
        if image_url.is_empty() || key.is_empty() {
            return Ok(None);
        }
        return Ok(Some(PageEntry { image_url, key }));
    }
    Ok(None)
}

fn parse_detail(body: &[u8]) -> Result<Detail, SourceError> {
    let mut detail = Detail {
        title: None,
        tags: Vec::new(),
        pages: Vec::new(),
    };
    for (number, value) in fields(body)? {
        let Field::Bytes(inner) = value else {
            continue;
        };
        match number {
            1 => detail.title = Some(parse_title(inner)?),
            3 => {
                for (tag_number, tag_value) in fields(inner)? {
                    if tag_number == 2
                        && let Some(name) = text(&tag_value)
                    {
                        detail.tags.push(name);
                    }
                }
            }
            13 => {
                if let Some(page) = parse_pages(inner)? {
                    detail.pages.push(page);
                }
            }
            _ => {}
        }
    }
    Ok(detail)
}

fn is_locked(entry: &ChapterEntry) -> bool {
    entry.is_free == Some(false)
}

impl Mangamee {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MangaMee".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("MangaMee ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            hide_locked: Mutex::new(false),
        }
    }

    fn hide_locked(&self) -> bool {
        self.hide_locked.lock().is_ok_and(|guard| *guard)
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/detail/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        let title_id = chapter
            .memo
            .get("titleId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        format!("{BASE_URL}/detail/{title_id}?episodeId={}", chapter.url)
    }

    async fn get(&self, url: &str) -> Result<Response, SourceError> {
        let request = Request::get(url).header("rsc", "1");
        self.net.send(request).await?.success()
    }

    async fn get_rsc<T: for<'de> Deserialize<'de>>(
        &self,
        url: &str,
        key: &str,
    ) -> Result<Option<T>, SourceError> {
        let response = self.get(url).await?;
        Ok(rsc::deserialize(&response.text(), key))
    }

    async fn title_detail(
        &self,
        title_id: &str,
        episode_id: Option<&str>,
    ) -> Result<Detail, SourceError> {
        let mut url = format!(
            "{API_URL}/title_detail?title_id={}",
            okhttp_encode(title_id)
        );
        if let Some(episode) = episode_id {
            url.push_str("&episode_id=");
            url.push_str(&okhttp_encode(episode));
        }
        let response = self.net.send(Request::get(url)).await?.success()?;
        parse_detail(&response.body)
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

fn okhttp_encode(input: &str) -> String {
    const EXCLUDED: &[char] = &[' ', '"', '\'', '<', '>', '#', '&', '=', '+', '%', '/'];
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        let ch = char::from(*byte);
        if ch.is_ascii_graphic() && !EXCLUDED.contains(&ch) {
            out.push(ch);
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn manga_from_title(title: MangaTitle) -> SManga {
    SManga {
        url: title.id.to_string(),
        title: Some(title.name),
        thumbnail_url: title.large_image.and_then(|image| image.src),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        ..SManga::default()
    }
}

fn xor(bytes: &mut [u8], key: &[u8]) {
    if key.is_empty() {
        return;
    }
    for (byte, &mask) in bytes.iter_mut().zip(key.iter().cycle()) {
        *byte ^= mask;
    }
}

fn decode_hex(text: &str) -> Vec<u8> {
    let digits: Vec<u8> = text.bytes().filter(u8::is_ascii_hexdigit).collect();
    let mut out = Vec::with_capacity(digits.len() / 2);
    for pair in digits.as_chunks::<2>().0 {
        let (Some(high), Some(low)) = (
            char::from(pair[0]).to_digit(16),
            char::from(pair[1]).to_digit(16),
        ) else {
            continue;
        };
        if let Ok(value) = u8::try_from(high * 16 + low) {
            out.push(value);
        }
    }
    out
}

#[async_trait]
impl Source for Mangamee {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::SwitchPreference {
            key: Some(HIDE_LOCKED_PREF.to_owned()),
            title: Some("Hide Locked Chapters".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(self.hide_locked()),
            default: false,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(enabled) = value
            && let Ok(mut guard) = self.hide_locked.lock()
        {
            *guard = enabled;
        }
        self.preferences().await
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let response: Option<RankingResponse> = self
            .get_rsc(&format!("{BASE_URL}/title-list/ranking"), "all")
            .await?;
        let mangas = response
            .and_then(|response| {
                response
                    .all
                    .ranking_list
                    .into_iter()
                    .find(|list| list.name.as_deref() == Some("総合"))
            })
            .map_or_else(Vec::new, |list| list.titles)
            .into_iter()
            .map(manga_from_title)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let response: Option<LatestResponse> = self
            .get_rsc(&format!("{BASE_URL}/title-list/todaysupdate"), "titleGroup")
            .await?;
        Ok(MangasPage {
            mangas: response
                .map_or_else(Vec::new, |response| response.title_group.titles)
                .into_iter()
                .map(manga_from_title)
                .collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/search-result/keyword/{}", okhttp_encode(query));
        let response: Option<SearchResponse> = self.get_rsc(&url, "popularTitles").await?;
        Ok(MangasPage {
            mangas: response
                .map_or_else(Vec::new, |response| response.popular_titles.titles)
                .into_iter()
                .map(manga_from_title)
                .collect(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = if fetch_details {
            let detail = self.title_detail(&manga.url, None).await?;
            let title = detail.title.unwrap_or_default();
            let mut description = String::new();
            if let Some(text) = &title.description_text {
                description.push_str(text);
            }
            if let Some(kana) = &title.kana_name {
                description.push_str("\n\nAlternative Title: ");
                description.push_str(kana);
            }
            let genre = detail.tags.join(", ");
            SManga {
                title: Some(title.name),
                author: title.mangaka,
                alt_titles: title.kana_name.into_iter().collect(),
                genres: detail.tags,
                description: Some(description),
                thumbnail_url: title.thumbnail,
                genre: Some(genre),
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: true,
                ..SManga::default()
            }
        } else {
            manga.clone()
        };
        let mut details = details;
        details.initialized = true;
        let chapter_list = if fetch_chapters {
            let response: Option<ChapterResponse> = self
                .get_rsc(
                    &format!("{BASE_URL}/all-episodes/{}", manga.url),
                    "allEpisodes",
                )
                .await?;
            let hide_locked = self.hide_locked();
            let mut entries: Vec<ChapterEntry> = response
                .map_or_else(Vec::new, |response| response.all_episodes.episodes)
                .into_iter()
                .filter(|entry| !hide_locked || !is_locked(entry))
                .collect();
            entries.reverse();
            entries
                .into_iter()
                .map(|entry| {
                    let lock = if is_locked(&entry) { LOCK } else { "" };
                    let mut memo = Map::new();
                    memo.insert("titleId".to_owned(), Value::from(manga.url.clone()));
                    SChapter {
                        content_access: if is_locked(&entry) {
                            ext_common::api::ContentAccess::Locked
                        } else {
                            ext_common::api::ContentAccess::Open
                        },
                        url: entry.id.to_string(),
                        name: format!("{lock}{}", entry.title),
                        memo,
                        ..SChapter::default()
                    }
                })
                .collect()
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let title_id = chapter
            .memo
            .get("titleId")
            .and_then(Value::as_str)
            .ok_or_else(|| missing("missing title id"))?
            .to_owned();
        let detail = self.title_detail(&title_id, Some(&chapter.url)).await?;
        if detail.pages.is_empty() {
            return Err(SourceError::Other(
                "This chapter is only accessible via the official マンガMee app.".to_owned(),
            ));
        }
        Ok(detail
            .pages
            .into_iter()
            .enumerate()
            .map(|(index, entry)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{}#key={}", entry.image_url, entry.key)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| missing("missing image url"))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let (plain, key) = url.split_once('#').map_or_else(
            || (url.clone(), None),
            |(plain, fragment)| {
                let key = fragment
                    .strip_prefix("key=")
                    .map(decode_hex)
                    .filter(|key| !key.is_empty());
                (plain.to_owned(), key)
            },
        );
        let mut fetched = self.fetch_to_file(&plain).await?;
        if let Some(key) = key {
            xor(&mut fetched.body, &key);
        }
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
    fn locked_chapters_get_the_lock_prefix() {
        let entry = ChapterEntry {
            id: 7,
            title: " 第4章".to_owned(),
            is_free: Some(false),
        };
        assert!(is_locked(&entry));
        let open = ChapterEntry {
            id: 8,
            title: "第1章".to_owned(),
            is_free: Some(true),
        };
        assert!(!is_locked(&open));
    }

    #[test]
    fn chapter_urls_carry_the_title_id() {
        let mut memo = Map::new();
        memo.insert("titleId".to_owned(), Value::from("53225"));
        let chapter = SChapter {
            url: "272597".to_owned(),
            memo,
            ..SChapter::default()
        };
        assert_eq!(
            Mangamee::chapter_url(&chapter),
            "https://manga-mee.jp/detail/53225?episodeId=272597"
        );
    }

    #[test]
    fn xor_round_trips_with_a_cycling_key() {
        let mut bytes = vec![1_u8, 2, 3, 4, 5];
        let original = bytes.clone();
        xor(&mut bytes, &[0xFF, 0x0F]);
        xor(&mut bytes, &[0xFF, 0x0F]);
        assert_eq!(bytes, original);
        assert_eq!(decode_hex("ab3cd"), vec![0xAB, 0x3C]);
    }

    #[test]
    fn protobuf_details_expose_title_and_tags() {
        let body = [
            0x0A, 0x07, 0x12, 0x05, b'T', b'i', b't', b'l', b'e', 0x1A, 0x04, 0x12, 0x02, b'T',
            b'a',
        ];
        let detail = parse_detail(&body).unwrap();
        assert_eq!(detail.title.unwrap_or_default().name, "Title");
        assert_eq!(detail.tags, vec!["Ta".to_owned()]);
        assert!(detail.pages.is_empty());
    }
}
