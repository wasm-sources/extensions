mod dto;
mod firestore;
mod markdown;

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    ChapterDto, LoginDto, PageDto, SeriesAccessDto, SeriesDto, SignUpDto, TokenDto, UserDto,
};
use crate::firestore::{Document, Query};
use crate::markdown::escape_markdown;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.mangamo.com";
const FIREBASE_API_KEY: &str = "AIzaSyCU00GBJ4BPSK5owyaXvHZIXwMJ5Rq5F8c";
const FUNCTIONS_URL: &str = "https://us-central1-mangamoapp1.cloudfunctions.net/api";
const IDENTITY_TOOLKIT_URL: &str = "https://identitytoolkit.googleapis.com/v1/accounts";
const PAGE_SIZE: i32 = 50;
const SESSION_TTL_MS: i64 = 3_599_000;

const USER_TOKEN_PREF: &str = "userToken";
const HIDE_COIN_MANGA_PREF: &str = "hideCoinManga";
const EXCLUSIVES_ONLY_PREF: &str = "onlyShowExclusives";
const OPTION_IN_BROWSE: &str = "inBrowse";
const OPTION_IN_SEARCH: &str = "inSearch";
const HIDE_COIN_MANGA_OPTION_CHAPTERS: &str = "chapters";

const SERIES_FIELDS: &[&str] = &[
    "id",
    "name",
    "name_lowercase",
    "description",
    "authors",
    "genres",
    "ongoing",
    "releaseStatusTag",
    "titleArt",
];
const SERIES_ACCESS_FIELDS: &[&str] = &[
    "maxFreeChapterNumber",
    "maxMeteredReadingChapterNumber",
    "onlyTransactional",
];
const QUERY_FIELDS: &[&str] = &[
    "id",
    "name",
    "name_lowercase",
    "description",
    "authors",
    "genres",
    "ongoing",
    "releaseStatusTag",
    "titleArt",
    "enabled",
    "onlyOnMangamo",
    "onlyTransactional",
];
const CHAPTER_FIELDS: &[&str] = &[
    "alwaysFree",
    "enabled",
    "id",
    "seriesId",
    "chapterNumber",
    "name",
    "createdAt",
    "onlyTransactional",
    "type",
];

const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;

static NEXT_OFFSETS: LazyLock<Mutex<HashMap<String, i32>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Default)]
struct Prefs {
    user_token: String,
    hide_coin: HashSet<String>,
    exclusives: HashSet<String>,
}

#[derive(Clone)]
struct Session {
    user_id: String,
    id_token: String,
    expires_at: i64,
}

struct Listing<'a> {
    key: &'a str,
    kind: ListingKind,
    hide_coin: bool,
    exclusives_only: bool,
    filter: Option<String>,
    order_latest: bool,
}

#[derive(Clone, Copy)]
enum ListingKind {
    Popular,
    Latest,
    Search,
}

impl ListingKind {
    fn matches(self, series: &SeriesDto, hide_coin: bool, exclusives_only: bool) -> bool {
        let hidden_coin = hide_coin && series.only_transactional == Some(true);
        let not_exclusive = exclusives_only && series.only_on_mangamo != Some(true);
        match self {
            Self::Popular => !hidden_coin,
            Self::Latest => series.enabled == Some(true) && !hidden_coin && !not_exclusive,
            Self::Search => !hidden_coin && !not_exclusive,
        }
    }
}

pub struct Mangamo {
    info: SourceInfo,
    net: Net,
    now: Clock,
    prefs: Mutex<Prefs>,
    session: tokio::sync::Mutex<Option<Session>>,
}

impl Mangamo {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 6_458_420_328_066_857_684,
                name: "Mangamo".to_owned(),
                lang: lang.to_owned(),
                is_configurable: true,
                supports_latest: true,
                display_name: format!("Mangamo ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            prefs: Mutex::new(Prefs::default()),
            session: tokio::sync::Mutex::new(None),
        }
    }

    fn flags(&self) -> (bool, bool) {
        self.prefs.lock().map_or((false, false), |prefs| {
            (
                prefs.hide_coin.contains(OPTION_IN_BROWSE),
                prefs.exclusives.contains(OPTION_IN_BROWSE),
            )
        })
    }

    fn search_flags(&self) -> (bool, bool) {
        self.prefs.lock().map_or((false, false), |prefs| {
            (
                prefs.hide_coin.contains(OPTION_IN_SEARCH),
                prefs.exclusives.contains(OPTION_IN_SEARCH),
            )
        })
    }

    fn hide_coin_chapters(&self) -> bool {
        self.prefs
            .lock()
            .is_ok_and(|prefs| prefs.hide_coin.contains(HIDE_COIN_MANGA_OPTION_CHAPTERS))
    }

    async fn session(&self) -> Result<Session, SourceError> {
        let mut guard = self.session.lock().await;
        let stored = self
            .prefs
            .lock()
            .map_or_else(|_| String::new(), |prefs| prefs.user_token.clone());
        let user_id = if stored.is_empty() {
            let created = self.sign_up().await?;
            if let Ok(mut prefs) = self.prefs.lock() {
                prefs.user_token.clone_from(&created);
            }
            created
        } else {
            stored
        };
        let now = (self.now)();
        if let Some(session) = guard
            .as_ref()
            .filter(|session| session.user_id == user_id && session.expires_at > now)
        {
            return Ok(session.clone());
        }
        let session = self.log_in(&user_id).await?;
        *guard = Some(session.clone());
        drop(guard);
        Ok(session)
    }

    async fn sign_up(&self) -> Result<String, SourceError> {
        let url = format!("{IDENTITY_TOOLKIT_URL}:signUp?key={FIREBASE_API_KEY}");
        let body = String::from("{\"returnSecureToken\":true}");
        let dto: SignUpDto = self.post_json(&url, &body).await?;
        Ok(dto.local_id)
    }

    async fn log_in(&self, user_id: &str) -> Result<Session, SourceError> {
        let body = format!(
            "{{\"purchaserInfo\":{{\"originalAppUserId\":{}}}}}",
            firestore::json_string(user_id)
        );
        let login: LoginDto = self
            .post_json(&format!("{FUNCTIONS_URL}/v3/login"), &body)
            .await?;
        let body = format!(
            "{{\"token\":{},\"returnSecureToken\":true}}",
            firestore::json_string(&login.access_token)
        );
        let url = format!("{IDENTITY_TOOLKIT_URL}:signInWithCustomToken?key={FIREBASE_API_KEY}");
        let token: TokenDto = self.post_json(&url, &body).await?;
        Ok(Session {
            user_id: user_id.to_owned(),
            id_token: token.id_token,
            expires_at: (self.now)() + SESSION_TTL_MS,
        })
    }

    async fn post_json<T: DeserializeOwned>(
        &self,
        url: &str,
        body: &str,
    ) -> Result<T, SourceError> {
        let request = Request::post(url, body.as_bytes().to_vec())
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(request).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse response: {error}")))
    }

    async fn get_series(&self, series_id: i32, mask: &[&str]) -> Result<Document, SourceError> {
        let token = self.session().await?.id_token;
        firestore::get_document(&self.net, &format!("Series/{series_id}"), mask, &token).await
    }

    async fn get_user(&self) -> Result<UserDto, SourceError> {
        let session = self.session().await?;
        let token = session.id_token;
        let document = firestore::get_document(
            &self.net,
            &format!("Users/{}", session.user_id),
            &["isSubscribed"],
            &token,
        )
        .await?;
        document.fields_as()
    }

    async fn get_chapters(&self, series_id: i32) -> Result<Vec<ChapterDto>, SourceError> {
        let token = self.session().await?.id_token;
        let query = Query {
            select: CHAPTER_FIELDS
                .iter()
                .map(|field| (*field).to_owned())
                .collect(),
            collection: "chapters".to_owned(),
            where_filter: None,
            order_by: vec![("chapterNumber".to_owned(), true)],
            offset: None,
            limit: None,
        };
        let documents =
            firestore::run_query(&self.net, &format!("Series/{series_id}"), &query, &token).await?;
        documents
            .iter()
            .map(chapter_fields)
            .collect::<Result<Vec<_>, _>>()
    }

    async fn get_series_page(
        &self,
        page: i32,
        listing: &Listing<'_>,
    ) -> Result<MangasPage, SourceError> {
        let key = listing.key;
        let kind = listing.kind;
        let hide_coin = listing.hide_coin;
        let exclusives_only = listing.exclusives_only;
        let mut next_offset = if page == 1 {
            0
        } else {
            NEXT_OFFSETS
                .lock()
                .ok()
                .and_then(|offsets| offsets.get(key).copied())
                .unwrap_or((page - 1) * PAGE_SIZE)
        };
        let token = self.session().await?.id_token;
        loop {
            let query = Query {
                select: QUERY_FIELDS
                    .iter()
                    .map(|field| (*field).to_owned())
                    .collect(),
                collection: "Series".to_owned(),
                where_filter: listing.filter.clone(),
                order_by: if listing.order_latest {
                    vec![("updatedAt".to_owned(), true)]
                } else {
                    Vec::new()
                },
                offset: Some(next_offset),
                limit: Some(PAGE_SIZE),
            };
            let documents = firestore::run_query(&self.net, "", &query, &token).await?;
            let series = documents
                .iter()
                .map(series_fields)
                .collect::<Result<Vec<_>, _>>()?;
            next_offset += i32::try_from(series.len()).unwrap_or(i32::MAX);
            if let Ok(mut offsets) = NEXT_OFFSETS.lock() {
                offsets.insert(key.to_owned(), next_offset);
            }
            let mangas: Vec<SManga> = series
                .iter()
                .filter(|series| kind.matches(series, hide_coin, exclusives_only))
                .map(to_smanga)
                .collect();
            let has_next_page = series.len() == usize::try_from(PAGE_SIZE).unwrap_or(50);
            if !mangas.is_empty() || !has_next_page {
                return Ok(MangasPage {
                    mangas,
                    has_next_page,
                });
            }
        }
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

fn chapter_fields(document: &Document) -> Result<ChapterDto, SourceError> {
    document.fields_as()
}

fn series_fields(document: &Document) -> Result<SeriesDto, SourceError> {
    document.fields_as()
}

fn to_smanga(series: &SeriesDto) -> SManga {
    SManga {
        url: series_url(series),
        title: Some(series.name.clone()),
        author: joined_names(series.authors.as_deref()),
        description: series
            .description
            .as_deref()
            .map(str::trim)
            .filter(|description| !description.is_empty())
            .map(escape_markdown),
        genre: joined_names(series.genres.as_deref()),
        status: series_status(series),
        thumbnail_url: series.title_art.clone(),
        initialized: true,
        ..SManga::default()
    }
}

fn joined_names(values: Option<&[crate::dto::NamedDto]>) -> Option<String> {
    let joined = values.map_or_else(String::new, |values| {
        values
            .iter()
            .map(|value| value.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    });
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

fn series_status(series: &SeriesDto) -> i32 {
    match series.release_status_tag.as_deref() {
        Some("Ongoing") => STATUS_ONGOING,
        Some("series-complete" | "Completed") => STATUS_COMPLETED,
        Some("Paused") => STATUS_ON_HIATUS,
        _ => {
            if series.ongoing == Some(true) {
                STATUS_ONGOING
            } else {
                0
            }
        }
    }
}

fn series_url(series: &SeriesDto) -> String {
    format!(
        "/catalog/{}?series={}",
        url_encode(&series.name_lowercase.replace(' ', "-")),
        series.id
    )
}

fn url_encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'*' | b'_') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn series_param(url: &str) -> Option<i32> {
    Url::parse(url)
        .ok()?
        .query_pairs()
        .find(|(key, _)| key == "series")?
        .1
        .parse()
        .ok()
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE_URL}{}", manga.url)
}

fn chapter_url(chapter: &SChapter) -> String {
    format!("{BASE_URL}{}", chapter.url)
}

fn to_s_chapters(
    chapters: &[ChapterDto],
    access: &SeriesAccessDto,
    is_subscribed: bool,
    hide_coin_chapters: bool,
) -> Vec<SChapter> {
    let mut out = Vec::new();
    let max_free = access.max_free_chapter_number.unwrap_or(0.0);
    let max_metered = access.max_metered_chapter_number().unwrap_or(0.0);
    for chapter in chapters {
        if chapter.enabled != Some(true) {
            continue;
        }
        let Some(number) = chapter.chapter_number else {
            continue;
        };
        let Some(name) = chapter.name.as_ref() else {
            continue;
        };
        let number64 = f64::from(number);
        let is_free = chapter.always_free == Some(true) || number64 <= max_free;
        let is_metered = number <= max_metered;
        let is_coin = chapter.only_transactional == Some(true)
            || (access.only_transactional == Some(true) && chapter.is_volume() && !is_free);
        if hide_coin_chapters && is_coin {
            continue;
        }
        let suffix = if is_coin {
            " \u{1FA99}"
        } else if is_free || is_subscribed {
            ""
        } else if is_metered {
            " \u{1F552}"
        } else {
            " \u{1F512}"
        };
        let mut chapter_name = name.clone();
        chapter_name.push_str(suffix);
        out.push(SChapter {
            url: format!("?series={}&chapter={}", chapter.series_id, chapter.id),
            name: chapter_name,
            chapter_number: number,
            date_upload: chapter.created_at.unwrap_or(0),
            ..SChapter::default()
        });
    }
    out
}

fn preference_screen(prefs: &Prefs) -> Vec<Preference> {
    let hide_coin: Vec<String> = prefs
        .hide_coin
        .iter()
        .filter(|value| {
            matches!(
                value.as_str(),
                OPTION_IN_BROWSE | OPTION_IN_SEARCH | HIDE_COIN_MANGA_OPTION_CHAPTERS
            )
        })
        .cloned()
        .collect();
    let exclusives: Vec<String> = prefs
        .exclusives
        .iter()
        .filter(|value| matches!(value.as_str(), OPTION_IN_BROWSE | OPTION_IN_SEARCH))
        .cloned()
        .collect();
    vec![
        Preference::EditTextPreference {
            key: Some(USER_TOKEN_PREF.to_owned()),
            title: Some("User Token".to_owned()),
            summary: Some(
                "If you are a paying user, enter your user token to authenticate.".to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(prefs.user_token.clone()),
            default: Some(String::new()),
            dialog_title: None,
            dialog_message: Some(
                "Copy your token from the Mangamo app by going to My Manga > Profile icon (top right) > About and tapping on the \"User\" string at the bottom.\n\nThen replace the auto-generated token you see below with your personal token."
                    .to_owned(),
            ),
            text: None,
        },
        Preference::MultiSelectListPreference {
            key: Some(HIDE_COIN_MANGA_PREF.to_owned()),
            title: Some("Hide Coin Manga".to_owned()),
            summary: Some(
                "Hide manga that require coins.\n\nFor technical reasons, manga where a subscription only gives access to some chapters are not considered coin manga, even if coins are required to access all chapters."
                    .to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(hide_coin),
            default: Some(Vec::new()),
            dialog_title: None,
            dialog_message: None,
            entries: vec![
                "Hide in Popular/Latest".to_owned(),
                "Hide in Search".to_owned(),
                "Hide Coin Chapters".to_owned(),
            ],
            entry_values: vec![
                OPTION_IN_BROWSE.to_owned(),
                OPTION_IN_SEARCH.to_owned(),
                HIDE_COIN_MANGA_OPTION_CHAPTERS.to_owned(),
            ],
        },
        Preference::MultiSelectListPreference {
            key: Some(EXCLUSIVES_ONLY_PREF.to_owned()),
            title: Some("Only Show Exclusives".to_owned()),
            summary: Some("Only show Mangamo-exclusive manga.".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(exclusives),
            default: Some(Vec::new()),
            dialog_title: None,
            dialog_message: None,
            entries: vec![
                "In Popular/Latest".to_owned(),
                "In Search".to_owned(),
            ],
            entry_values: vec![
                OPTION_IN_BROWSE.to_owned(),
                OPTION_IN_SEARCH.to_owned(),
            ],
        },
    ]
}

#[async_trait]
impl Source for Mangamo {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.prefs.lock().map_or_else(
            |_| preference_screen(&Prefs::default()),
            |prefs| preference_screen(&prefs),
        ))
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let Ok(mut prefs) = self.prefs.lock() {
            match (position, value) {
                (0, PrefValue::Text(token)) => prefs.user_token = token,
                (1, PrefValue::Multi(values)) => prefs.hide_coin = values.into_iter().collect(),
                (2, PrefValue::Multi(values)) => prefs.exclusives = values.into_iter().collect(),
                _ => {}
            }
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (hide_coin, exclusives_only) = self.flags();
        let filter = if exclusives_only {
            firestore::and_filter(&[
                firestore::field_filter("enabled", "EQUAL", &firestore::typed_bool(true)),
                firestore::field_filter("onlyOnMangamo", "EQUAL", &firestore::typed_bool(true)),
            ])
        } else {
            firestore::field_filter("enabled", "EQUAL", &firestore::typed_bool(true))
        };
        self.get_series_page(
            page,
            &Listing {
                key: &format!("popular {hide_coin} {exclusives_only}"),
                kind: ListingKind::Popular,
                hide_coin,
                exclusives_only,
                filter: Some(filter),
                order_latest: false,
            },
        )
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (hide_coin, exclusives_only) = self.flags();
        self.get_series_page(
            page,
            &Listing {
                key: &format!("latest {hide_coin} {exclusives_only}"),
                kind: ListingKind::Latest,
                hide_coin,
                exclusives_only,
                filter: None,
                order_latest: true,
            },
        )
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let (hide_coin, exclusives_only) = self.search_flags();
        let prefix = query.to_lowercase();
        let filter = firestore::and_filter(&[
            firestore::field_filter("enabled", "EQUAL", &firestore::typed_bool(true)),
            firestore::field_filter(
                "name_lowercase",
                "GREATER_THAN_OR_EQUAL",
                &firestore::typed_string(&prefix),
            ),
            firestore::field_filter(
                "name_lowercase",
                "LESS_THAN_OR_EQUAL",
                &firestore::typed_string(&format!("{prefix}\u{f8ff}")),
            ),
        ]);
        self.get_series_page(
            page,
            &Listing {
                key: &format!("search {hide_coin} {exclusives_only} {prefix}"),
                kind: ListingKind::Search,
                hide_coin,
                exclusives_only,
                filter: Some(filter),
                order_latest: false,
            },
        )
        .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let series_id = series_param(&manga_url(&manga))
            .ok_or_else(|| SourceError::Other("Missing series id".to_owned()))?;
        let mut mask: Vec<&str> = Vec::new();
        if fetch_details {
            mask.extend_from_slice(SERIES_FIELDS);
        }
        if fetch_chapters {
            mask.extend_from_slice(SERIES_ACCESS_FIELDS);
        }
        let series = self.get_series(series_id, &mask).await?;
        let user = if fetch_chapters {
            Some(self.get_user().await?)
        } else {
            None
        };
        let chapter_list = if fetch_chapters {
            Some(self.get_chapters(series_id).await?)
        } else {
            None
        };
        let mut updated = if fetch_details {
            to_smanga(&series.fields_as::<SeriesDto>()?)
        } else {
            manga
        };
        updated.initialized = true;
        let chapter_list = match chapter_list {
            Some(list) => {
                let access = series.fields_as::<SeriesAccessDto>()?;
                to_s_chapters(
                    &list,
                    &access,
                    user.is_some_and(|user| user.is_subscribed == Some(true)),
                    self.hide_coin_chapters(),
                )
            }
            None => chapters,
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = Url::parse(&chapter_url(chapter))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let param = |name: &str| {
            url.query_pairs()
                .find(|(key, _)| key == name)
                .and_then(|(_, value)| value.parse::<i32>().ok())
        };
        let series_id =
            param("series").ok_or_else(|| SourceError::Other("Missing series id".to_owned()))?;
        let chapter_id =
            param("chapter").ok_or_else(|| SourceError::Other("Missing chapter id".to_owned()))?;
        let token = self.session().await?.id_token;
        let body = format!("{{\"idToken\":{}}}", firestore::json_string(&token));
        let request = Request::post(
            format!("{FUNCTIONS_URL}/page/{series_id}/{chapter_id}"),
            body.into_bytes(),
        )
        .header("Content-Type", "application/json")
        .header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(request).await?;
        if response.code == 401 {
            return Err(SourceError::Other(
                "You don't have access to this chapter. Paying users can enter their user token in the extension settings."
                    .to_owned(),
            ));
        }
        if !response.is_success() {
            return Err(SourceError::Http {
                code: response.code,
            });
        }
        let mut pages: Vec<PageDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse pages: {error}")))?;
        pages.sort_by_key(|page| page.page_number);
        Ok(pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.uri.clone()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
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
    fn builds_series_urls_and_statuses() {
        let series = SeriesDto {
            id: 100,
            name: "Title".to_owned(),
            name_lowercase: "the beginning of the end".to_owned(),
            description: None,
            authors: None,
            genres: None,
            ongoing: None,
            release_status_tag: Some("Paused".to_owned()),
            title_art: None,
            enabled: Some(true),
            only_on_mangamo: None,
            only_transactional: None,
        };
        assert_eq!(
            series_url(&series),
            "/catalog/the-beginning-of-the-end?series=100"
        );
        assert_eq!(series_status(&series), STATUS_ON_HIATUS);
        assert_eq!(url_encode("a b/c"), "a%20b%2Fc");
    }

    #[test]
    fn reads_the_series_parameter() {
        assert_eq!(
            series_param("https://www.mangamo.com/catalog/x?series=100"),
            Some(100)
        );
        assert_eq!(series_param("https://www.mangamo.com/catalog/x"), None);
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
