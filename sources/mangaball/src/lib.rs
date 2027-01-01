mod dto;
mod filters;
mod markdown;

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use tokio::sync::mpsc::Sender;

use crate::dto::{
    ChapterDetailResponse, ChapterListResponse, SearchResponse, TitleIdRequest, TitleResponse,
    ViewRequest,
};
use crate::filters::{
    CONTENT, DEMOGRAPHICS, FORMATS, GENRES, ORIGINAL_LANGUAGES, POSITION_CONTENT,
    POSITION_DEMOGRAPHIC, POSITION_FORMAT, POSITION_GENRE, POSITION_ORIGINAL_LANGUAGE,
    POSITION_STATUS, POSITION_TAG_MODE, POSITION_THEME, POSITION_TRANSLATED_LANGUAGE,
    POSITION_TYPE, STATUSES, TAG_MODES, THEMES, TYPE,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangaball.net";
const NSFW_PREF: &str = "nsfw_pref";
const BLACKLIST_PREF: &str = "scanlator_blacklist_pref";
const SEARCH_PATH: &str = "/api/v1/title/search-advanced";
const DETAIL_PATH: &str = "/api/v1/title/detail/";
const CHAPTER_LIST_PATH: &str = "/api/v1/chapter/chapter-listing-by-title-id";
const CHAPTER_DETAIL_PATH: &str = "/api/v1/chapter-detail";
const VIEWS_PATH: &str = "/api/v1/views/update";

const SOURCE_IDS: &[(&str, i64)] = &[
    ("pl", 5_768_573_366_655_393_544),
    ("pt-BR", 35_546_023_386_335_815),
    ("ro", 3_357_030_332_736_127_152),
    ("ru", 7_203_647_082_681_930_008),
    ("sk", 8_131_533_018_433_339_643),
    ("sl", 1_966_275_254_426_034_210),
    ("sq", 7_985_165_645_382_797_194),
    ("sr", 4_654_428_466_578_189_678),
    ("sv", 4_940_984_854_904_039_527),
    ("ta", 1_133_911_619_191_823_359),
    ("th", 6_778_483_817_278_233_868),
    ("tr", 8_648_105_733_020_574_748),
    ("uk", 6_193_642_890_428_176_406),
    ("vi", 117_702_463_567_484_484),
    ("zh", 1_555_837_267_200_004_397),
];

pub struct Mangaball {
    info: SourceInfo,
    lang: String,
    net: Net,
    _now: Clock,
    nsfw: Mutex<bool>,
    blacklist: Mutex<BTreeSet<String>>,
    known_scanlators: Mutex<BTreeSet<String>>,
}

impl Mangaball {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        let id = SOURCE_IDS
            .iter()
            .find(|(code, _)| *code == lang)
            .map_or(0, |(_, id)| *id);
        let display_name = format!("Manga Ball ({})", lang.to_uppercase());
        Self {
            info: SourceInfo {
                id,
                name: "Manga Ball".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name,
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            lang: lang.to_owned(),
            net,
            _now: now,
            nsfw: Mutex::new(false),
            blacklist: Mutex::new(BTreeSet::new()),
            known_scanlators: Mutex::new(BTreeSet::new()),
        }
    }

    fn hide_nsfw(&self) -> bool {
        self.nsfw.lock().is_ok_and(|guard| *guard)
    }

    fn blacklist(&self) -> BTreeSet<String> {
        self.blacklist.lock().map_or_default(|guard| guard.clone())
    }

    async fn get(&self, url: String) -> Result<Response, SourceError> {
        self.net
            .send(Request::get(url).header("Referer", format!("{BASE_URL}/")))
            .await
    }

    fn post(path: &str, body: Vec<u8>) -> Request {
        Request::post(format!("{BASE_URL}{path}"), body)
            .header("Content-Type", "application/json")
            .header("Referer", format!("{BASE_URL}/"))
    }

    async fn search_advanced(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
        sort_by: Option<&str>,
        sort_order: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let sort = filters::sort_selection(changes);
        let effective_sort_by = sort_by
            .map(str::to_owned)
            .or_else(|| {
                sort.and_then(|selection| filters::sort_key(selection.index).map(str::to_owned))
            })
            .or_else(|| {
                if query.trim().is_empty() {
                    Some("lastupdate".to_owned())
                } else {
                    None
                }
            });
        let effective_sort_order = sort_order.map_or_else(
            || {
                if sort.is_some_and(|selection| selection.ascending) {
                    "asc".to_owned()
                } else {
                    "desc".to_owned()
                }
            },
            str::to_owned,
        );
        let mut params = [
            ("page".to_owned(), page.to_string()),
            ("limit".to_owned(), "24".to_owned()),
        ]
        .to_vec();
        if let Some(value) = effective_sort_by {
            params.push(("sort_by".to_owned(), value));
            params.push(("sort_order".to_owned(), effective_sort_order));
        }
        let tag_mode = filters::select_value(changes, POSITION_TAG_MODE, TAG_MODES)
            .unwrap_or_else(|| "AND".to_owned());
        params.push(("tag_mode".to_owned(), tag_mode));
        params.push((
            "adult_mode".to_owned(),
            if self.hide_nsfw() {
                "no_18".to_owned()
            } else {
                "all".to_owned()
            },
        ));
        if !query.trim().is_empty() {
            params.push(("keyword".to_owned(), query.trim().to_owned()));
        }
        if filters::check_box(changes, POSITION_TRANSLATED_LANGUAGE, true) {
            params.push((
                "chapterLanguage".to_owned(),
                site_langs(&self.lang).join(","),
            ));
        }
        for (position, options, name) in [
            (POSITION_TYPE, TYPE, "type"),
            (
                POSITION_ORIGINAL_LANGUAGE,
                ORIGINAL_LANGUAGES,
                "originalLanguage",
            ),
            (POSITION_DEMOGRAPHIC, DEMOGRAPHICS, "publicationDemographic"),
            (POSITION_STATUS, STATUSES, "status"),
        ] {
            if let Some(value) = filters::select_value(changes, position, options) {
                params.push((name.to_owned(), value));
            }
        }
        let mut included = Vec::new();
        let mut excluded = Vec::new();
        for (position, options) in [
            (POSITION_CONTENT, CONTENT),
            (POSITION_FORMAT, FORMATS),
            (POSITION_GENRE, GENRES),
            (POSITION_THEME, THEMES),
        ] {
            let states = filters::tri_states(changes, position, options);
            included.extend(states.included);
            excluded.extend(states.excluded);
        }
        if !included.is_empty() {
            params.push(("included_tags".to_owned(), included.join(",")));
        }
        if !excluded.is_empty() {
            params.push(("excluded_tags".to_owned(), excluded.join(",")));
        }
        let url = with_query(&format!("{BASE_URL}{SEARCH_PATH}"), &params);
        self.fetch_search(url).await
    }

    async fn fetch_search(&self, url: String) -> Result<MangasPage, SourceError> {
        let response = self.get(url).await?.success()?;
        let parsed: SearchResponse = parse_json(&response.text())?;
        let mangas = parsed
            .data
            .iter()
            .filter_map(crate::dto::MangaDto::to_s_manga)
            .collect();
        let has_next_page = parsed.has_next_page();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn get_manga_details(&self, id: &str) -> Result<SManga, SourceError> {
        let response = self
            .get(format!("{BASE_URL}{DETAIL_PATH}{id}"))
            .await?
            .success()?;
        let parsed: TitleResponse = parse_json(&response.text())?;
        Ok(parsed.data.to_s_manga())
    }

    async fn get_chapter_list(&self, title_id: &str) -> Result<Vec<SChapter>, SourceError> {
        let body: String = serde_json::to_string(&TitleIdRequest { title_id })
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let response = self
            .net
            .send(Self::post(CHAPTER_LIST_PATH, body.into_bytes()))
            .await?
            .success()?;
        let parsed: ChapterListResponse = parse_json(&response.text())?;
        let langs = site_langs(&self.lang);
        let chapters = parsed
            .data
            .iter()
            .filter_map(|chapter| chapter.to_s_chapter(langs))
            .collect::<Vec<_>>();
        self.remember_scanlators(
            chapters
                .iter()
                .filter_map(|chapter| chapter.scanlator.clone())
                .collect(),
        );
        let blacklist = self.blacklist();
        Ok(chapters
            .into_iter()
            .filter(|chapter| {
                !chapter
                    .scanlator
                    .as_ref()
                    .is_some_and(|name| blacklist.contains(&name.trim().to_lowercase()))
            })
            .collect())
    }

    fn remember_scanlators(&self, names: Vec<String>) {
        if let Ok(mut guard) = self.known_scanlators.lock() {
            for name in names {
                if !name.trim().is_empty() {
                    let _ = guard.insert(name);
                }
            }
        }
    }

    async fn update_views(&self, chapter_id: &str) {
        let Ok(body) = serde_json::to_string(&ViewRequest {
            object_id: chapter_id,
            object_type: "chapter",
        }) else {
            return;
        };
        let _response = self
            .net
            .send(Self::post(VIEWS_PATH, body.into_bytes()))
            .await;
    }

    fn current_preferences(&self) -> Vec<Preference> {
        let nsfw = self.hide_nsfw();
        let blacklist = self.blacklist().into_iter().collect::<Vec<_>>();
        let mut scanlators = self
            .known_scanlators
            .lock()
            .map_or_default(|guard| guard.iter().cloned().collect::<Vec<_>>());
        scanlators.sort_by_key(|name| name.to_lowercase());
        vec![
            Preference::SwitchPreference {
                key: Some(NSFW_PREF.to_owned()),
                title: Some("Hide NSFW content".to_owned()),
                summary: Some("Hide titles marked as 18+".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(nsfw),
                default: false,
            },
            Preference::MultiSelectListPreference {
                key: Some(BLACKLIST_PREF.to_owned()),
                title: Some("Scanlator blacklist".to_owned()),
                summary: Some(
                    "Hide chapters from the selected scanlators. The list fills up automatically as you browse titles."
                        .to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(blacklist),
                default: Some(Vec::new()),
                dialog_title: None,
                dialog_message: None,
                entries: scanlators.clone(),
                entry_values: scanlators,
            },
        ]
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url.to_owned()).await?.success()?.into_fetched())
    }
}

#[async_trait]
impl Source for Mangaball {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filter_list())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.current_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        match (position, value) {
            (0, PrefValue::Bool(enabled)) => {
                if let Ok(mut guard) = self.nsfw.lock() {
                    *guard = enabled;
                }
            }
            (1, PrefValue::Multi(values)) => {
                if let Ok(mut guard) = self.blacklist.lock() {
                    *guard = values.into_iter().collect();
                }
            }
            _ => {}
        }
        Ok(self.current_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_advanced(page, "", &[], Some("views"), Some("desc"))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_advanced(page, "", &[], Some("lastupdate"), Some("desc"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.search_advanced(page, query, filters, None, None).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let title_id = memo_id(&manga).map(str::to_owned);
        if fetch_chapters && let Some(id) = &title_id {
            let mut details = if fetch_details {
                self.get_manga_details(id).await?
            } else {
                manga
            };
            details.initialized = true;
            let chapters = self.get_chapter_list(id).await?;
            return Ok(MangaUpdate {
                manga: details,
                chapters,
                related: None,
            });
        }
        let source = title_id.as_deref().unwrap_or(&manga.url).to_owned();
        let mut updated_manga = if title_id.is_none() || fetch_details {
            self.get_manga_details(&source).await?
        } else {
            manga
        };
        let updated_chapters = if fetch_chapters {
            let id = memo_id(&updated_manga).unwrap_or_default().to_owned();
            self.get_chapter_list(&id).await?
        } else {
            chapters
        };
        updated_manga.initialized = true;
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| {
            let id = memo_id(manga).unwrap_or(&manga.url);
            format!("{BASE_URL}/title-detail/{id}")
        });
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/chapter-detail/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = with_query(
            &format!("{BASE_URL}{CHAPTER_DETAIL_PATH}"),
            &[("chapter_id".to_owned(), chapter.url.clone())],
        );
        let response = self.get(url).await?.success()?;
        let parsed: ChapterDetailResponse = parse_json(&response.text())?;
        self.update_views(&chapter.url).await;
        Ok(parsed
            .data
            .chapter
            .pages
            .iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url.clone()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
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

fn memo_id(manga: &SManga) -> Option<&str> {
    manga.memo.get("id").and_then(serde_json::Value::as_str)
}

fn parse_json<T: serde::de::DeserializeOwned>(body: &str) -> Result<T, SourceError> {
    serde_json::from_str(body).map_err(|error| SourceError::Other(error.to_string()))
}

fn with_query(base: &str, params: &[(String, String)]) -> String {
    let mut url = base.to_owned();
    for (index, (key, value)) in params.iter().enumerate() {
        url.push(if index == 0 { '?' } else { '&' });
        url.push_str(&encode_query(key));
        url.push('=');
        url.push_str(&encode_query(value));
    }
    url
}

fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn site_langs(lang: &str) -> &'static [&'static str] {
    match lang {
        "ar" => &["ar"],
        "bg" => &["bg"],
        "bn" => &["bn"],
        "ca" => &["ca", "ca-ad", "ca-es", "ca-fr", "ca-it", "ca-pt"],
        "cs" => &["cs"],
        "da" => &["da"],
        "de" => &["de"],
        "el" => &["el"],
        "en" => &["en"],
        "es" => &["es", "es-ar", "es-mx", "es-es", "es-la", "es-419"],
        "fa" => &["fa"],
        "fi" => &["fi"],
        "fr" => &["fr"],
        "he" => &["he"],
        "hi" => &["hi"],
        "hu" => &["hu"],
        "id" => &["id"],
        "it" => &["it", "it-it"],
        "is" => &["ib", "ib-is", "is"],
        "ja" => &["ja", "jp"],
        "ko" => &["ko", "kr"],
        "kn" => &["kn", "kn-in", "kn-my", "kn-sg", "kn-tw"],
        "ml" => &["ml", "ml-in", "ml-my", "ml-sg", "ml-tw"],
        "ms" => &["ms"],
        "ne" => &["ne"],
        "nl" => &["nl", "nl-be"],
        "no" => &["no"],
        "pl" => &["pl"],
        "pt-BR" => &["pt-br", "pt-pt"],
        "ro" => &["ro"],
        "ru" => &["ru"],
        "sk" => &["sk"],
        "sl" => &["sl"],
        "sq" => &["sq"],
        "sr" => &["sr", "sr-cyrl"],
        "sv" => &["sv"],
        "ta" => &["ta"],
        "th" => &["th", "th-hk", "th-kh", "th-la", "th-my", "th-sg"],
        "tr" => &["tr"],
        "uk" => &["uk"],
        "vi" => &["vi"],
        "zh" => &["zh", "zh-cn", "zh-hk", "zh-mo", "zh-sg", "zh-tw", "cn"],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_language_codes_to_the_site_languages() {
        assert_eq!(
            site_langs("zh"),
            ["zh", "zh-cn", "zh-hk", "zh-mo", "zh-sg", "zh-tw", "cn"]
        );
        assert_eq!(site_langs("pt-BR"), ["pt-br", "pt-pt"]);
        assert_eq!(site_langs("pl"), ["pl"]);
        assert!(matches!(site_langs("unknown"), []));
    }

    #[test]
    fn query_values_are_encoded_like_the_http_builder() {
        assert_eq!(
            with_query(
                "https://mangaball.net/search",
                &[
                    ("page".to_owned(), "1".to_owned()),
                    ("chapterLanguage".to_owned(), "zh,zh-cn".to_owned()),
                ],
            ),
            "https://mangaball.net/search?page=1&chapterLanguage=zh%2Czh-cn"
        );
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
