mod dto;
mod filters;
mod markdown;
mod seroval;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    BookDto, CatalogueDto, CatalogueInput, ChapterDto, ChapterListDto, ChapterPagesDto,
    LabelListItemDto,
};
use crate::filters::{FilterLabels, apply_filters, build_filters};
use crate::seroval::{SerovalValue, seroval_payload, server_fn_result};
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const API_URL: &str = "https://api.inuko.me/v2";
const IMAGE_HOST: &str = "static.inuko.me";
const PAGE_SIZE: i64 = 40;
const NOT_FOUND: &str = "Не найдено";
const DELAY_MS: i64 = 4 * 24 * 60 * 60 * 1_000;

const FN_CATALOGUE: &str = "5e920c6f2538a89f74b8cc297001d862340f690c4684e8ab6c14522960998b2e";
const FN_BOOK: &str = "f1eb190aebb53f98ebd70df7ef5ec57105819b52503dba8d8943811d2bced2f2";
const FN_CHAPTERS: &str = "1c9d8e028fe5eab8c867ee5fc39b0a75acc20270c6cecf479cfd582404e947bc";
const FN_CHAPTER: &str = "c342d30c43b5931eec428542eb9d2bf68431a41a046ae931929f8f018d7f5505";

const READING_RESTRICTIONS: &[&str] = &["NONE", "AUTHORIZED_ONLY", "LIBRARY_ONLY"];
const IMAGE_KEY: &[u8] = b"UySkp0BzPhwlvP2V";

const PREF_TITLE_LANGUAGE: &str = "inkstory_title_language";
const PREF_DEDUPE: &str = "inkstory_one_per_chapter";
const PREF_PREFERRED_GROUPS: &str = "inkstory_preferred_groups";
const PREF_BLOCKED_GROUPS: &str = "inkstory_blocked_groups";
const PREF_DELAY: &str = "delay_chapters";

#[derive(Clone, Debug)]
struct Prefs {
    title_language: String,
    dedupe: bool,
    preferred_groups: String,
    blocked_groups: String,
    delay: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            title_language: "ru".to_owned(),
            dedupe: false,
            preferred_groups: String::new(),
            blocked_groups: String::new(),
            delay: false,
        }
    }
}

pub struct InkStory {
    config: Site,
    info: SourceInfo,
    net: Net,
    now: Clock,
    prefs: Mutex<Prefs>,
    labels: Mutex<Option<FilterLabels>>,
}

impl InkStory {
    #[must_use]
    pub fn new(config: Site, net: Net, now: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: true,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self {
            config,
            info,
            net,
            now,
            prefs: Mutex::new(Prefs::default()),
            labels: Mutex::new(None),
        }
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn prefs(&self) -> Result<Prefs, SourceError> {
        self.prefs
            .lock()
            .map(|guard| guard.clone())
            .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))
    }

    fn cached_labels(&self) -> Option<FilterLabels> {
        self.labels.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_labels(&self) -> Result<FilterLabels, SourceError> {
        let mut url = Url::parse(&format!("{API_URL}/labels"))
            .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))?;
        url.query_pairs_mut()
            .append_pair("serviceName", &self.config.service_name);
        let response = self
            .net
            .send(Request::get(url.to_string()))
            .await?
            .success()?;
        let items: Vec<LabelListItemDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("labels json: {error}")))?;
        let genres = items
            .iter()
            .filter(|item| item.kind == "GENRE")
            .map(|item| (item.name.clone(), item.id.clone()))
            .collect();
        let tags = items
            .iter()
            .filter(|item| item.kind == "TAG")
            .map(|item| (item.name.clone(), item.id.clone()))
            .collect();
        let labels = FilterLabels { genres, tags };
        if let Ok(mut guard) = self.labels.lock() {
            *guard = Some(labels.clone());
        }
        Ok(labels)
    }

    async fn server_fn_opt<T: DeserializeOwned>(
        &self,
        id: &str,
        data: &SerovalValue,
    ) -> Result<Option<T>, SourceError> {
        let mut url = self.base()?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("cannot build serverFn path".to_owned()))?
            .extend(["_serverFn", id]);
        let payload = seroval_payload(data);
        let encoded = encode_query_value(&payload);
        url.set_query(Some(&format!("payload={encoded}")));

        let request = Request::get(url.to_string())
            .header("Accept", "application/json")
            .header("x-tsr-serverFn", "true")
            .header("Referer", format!("{}/", self.config.base_url));
        let response = self.net.send(request).await?.success()?;
        let root: Value = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("serverFn json: {error}")))?;
        let Some(value) = server_fn_result(&root)? else {
            return Ok(None);
        };
        let parsed = serde_json::from_value(value)
            .map_err(|error| SourceError::Other(format!("serverFn decode: {error}")))?;
        Ok(Some(parsed))
    }

    async fn server_fn<T: DeserializeOwned>(
        &self,
        id: &str,
        data: &SerovalValue,
    ) -> Result<T, SourceError> {
        self.server_fn_opt(id, data)
            .await?
            .ok_or_else(|| SourceError::Other(NOT_FOUND.to_owned()))
    }

    async fn get_book(&self, slug: &str) -> Result<Option<BookDto>, SourceError> {
        let data = SerovalValue::Object(vec![
            ("slug".to_owned(), SerovalValue::String(slug.to_owned())),
            ("createView".to_owned(), SerovalValue::Bool(false)),
        ]);
        self.server_fn_opt(FN_BOOK, &data).await
    }

    async fn catalogue(
        &self,
        input: &CatalogueInput,
        page: i32,
    ) -> Result<MangasPage, SourceError> {
        let dto: CatalogueDto = self.server_fn(FN_CATALOGUE, &input.to_seroval()).await?;
        let title_language = self.prefs()?.title_language;
        let mangas = dto
            .books
            .iter()
            .map(|book| book.to_smanga(&title_language))
            .collect();
        let has_next_page = i64::from(page) * PAGE_SIZE < dto.total;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn get_chapters(&self, slug: &str, book_id: &str) -> Result<Vec<SChapter>, SourceError> {
        let prefs = self.prefs()?;
        let data = SerovalValue::String(book_id.to_owned());
        let chapter_list: ChapterListDto = self.server_fn(FN_CHAPTERS, &data).await?;
        let now_ms = (self.now)();
        Ok(filter_chapters(chapter_list, slug, &prefs, now_ms))
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.first().copied() != Some("content") {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).copied().filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let Some(book) = self.get_book(slug).await? else {
            return Ok(None);
        };
        let title_language = self.prefs()?.title_language;
        let mut details = book.to_smanga_details(&title_language);
        details.initialized = true;
        Ok(Some(details))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        let request = Request::get(url).header("Referer", format!("{}/", self.config.base_url));
        let mut response = self.net.send(request).await?.success()?;
        if is_xor_image(url) {
            xor_in_place(&mut response.body, IMAGE_KEY);
        }
        Ok(response.into_fetched())
    }
}

fn filter_chapters(
    chapter_list: ChapterListDto,
    slug: &str,
    prefs: &Prefs,
    now_ms: i64,
) -> Vec<SChapter> {
    let blocked: HashSet<String> = group_list(&prefs.blocked_groups).into_iter().collect();
    let chapters: Vec<ChapterDto> = chapter_list
        .chapters
        .into_iter()
        .filter(|ch| ch.groups().iter().all(|g| !blocked.contains(g)))
        .collect();

    let shown = if prefs.dedupe {
        let preferred = group_list(&prefs.preferred_groups);
        let branch_order: HashMap<String, usize> = chapter_list
            .branches
            .into_iter()
            .enumerate()
            .map(|(idx, branch)| (branch.id, idx))
            .collect();
        dedupe_chapters(chapters, &preferred, &branch_order)
    } else {
        chapters
    };

    let list: Vec<SChapter> = shown.iter().map(|ch| ch.to_schapter(slug)).collect();
    if !prefs.delay {
        return list;
    }
    let hide_after = now_ms.saturating_sub(DELAY_MS);
    list.into_iter()
        .filter(|ch| ch.date_upload <= hide_after)
        .collect()
}

fn dedupe_chapters(
    chapters: Vec<ChapterDto>,
    preferred: &[String],
    branch_order: &HashMap<String, usize>,
) -> Vec<ChapterDto> {
    let mut group_indices: HashMap<(Option<u64>, u64), usize> = HashMap::new();
    let mut groups: Vec<Vec<ChapterDto>> = Vec::new();
    for ch in chapters {
        let key = ch.key();
        if let Some(group) = group_indices.get(&key).and_then(|&idx| groups.get_mut(idx)) {
            group.push(ch);
        } else {
            let idx = groups.len();
            group_indices.insert(key, idx);
            groups.push(vec![ch]);
        }
    }
    groups
        .into_iter()
        .filter_map(|uploads| pick_chapter(uploads, preferred, branch_order))
        .collect()
}

fn pick_chapter(
    uploads: Vec<ChapterDto>,
    preferred: &[String],
    branch_order: &HashMap<String, usize>,
) -> Option<ChapterDto> {
    for group in preferred {
        if let Some(pos) = uploads
            .iter()
            .position(|ch| ch.groups().iter().any(|g| g == group))
        {
            return uploads.into_iter().nth(pos);
        }
    }
    uploads.into_iter().min_by_key(|ch| {
        branch_order
            .get(&ch.branch_id)
            .copied()
            .unwrap_or(usize::MAX)
    })
}

fn group_list(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

fn encode_query_value(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

fn reading_restrictions() -> Vec<String> {
    READING_RESTRICTIONS
        .iter()
        .map(|s| (*s).to_owned())
        .collect()
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

fn is_xor_image(raw_url: &str) -> bool {
    let Ok(url) = Url::parse(raw_url) else {
        return false;
    };
    if url.host_str() != Some(IMAGE_HOST) {
        return false;
    }
    let Some(last) = url.path_segments().and_then(Iterator::last) else {
        return false;
    };
    let stem = last.rsplit_once('.').map_or(last, |(prefix, _)| prefix);
    stem.len() == 36 && stem.as_bytes().get(14) == Some(&b'x')
}

fn xor_in_place(data: &mut [u8], key: &[u8]) {
    if key.is_empty() {
        return;
    }
    for (byte, key_byte) in data.iter_mut().zip(key.iter().cycle()) {
        *byte ^= *key_byte;
    }
}

#[async_trait]
impl Source for InkStory {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let input = CatalogueInput {
            size: PAGE_SIZE,
            page: i64::from(page - 1),
            sort: Some("viewsCount".to_owned()),
            order_by: Some("desc".to_owned()),
            reading_restriction: Some(reading_restrictions()),
            ..CatalogueInput::default()
        };
        self.catalogue(&input, page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let input = CatalogueInput {
            size: PAGE_SIZE,
            page: i64::from(page - 1),
            sort: Some("latestChapterAt".to_owned()),
            order_by: Some("desc".to_owned()),
            reading_restriction: Some(reading_restrictions()),
            ..CatalogueInput::default()
        };
        self.catalogue(&input, page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = absolute_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        let trimmed = query.trim();
        let mut input = CatalogueInput {
            size: PAGE_SIZE,
            page: i64::from(page - 1),
            reading_restriction: Some(reading_restrictions()),
            search: (!trimmed.is_empty()).then(|| trimmed.to_owned()),
            ..CatalogueInput::default()
        };
        let labels = self.cached_labels();
        apply_filters(&mut input, filters, labels.as_ref());
        self.catalogue(&input, page).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(labels) = self.cached_labels() {
            return Ok(build_filters(Some(&labels)));
        }
        let _preload = self.load_labels().await;
        Ok(build_filters(None))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let existing_id = manga
            .memo
            .get("id")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let details = if fetch_details || existing_id.is_none() {
            let book = self
                .get_book(&manga.url)
                .await?
                .ok_or_else(|| SourceError::Other(NOT_FOUND.to_owned()))?;
            let title_language = self.prefs()?.title_language;
            Some(book.to_smanga_details(&title_language))
        } else {
            None
        };
        let chapter_list = if fetch_chapters {
            let book_id = existing_id
                .or_else(|| {
                    details
                        .as_ref()
                        .and_then(|d| d.memo.get("id"))
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned)
                })
                .ok_or_else(|| SourceError::Other("missing book id".to_owned()))?;
            self.get_chapters(&manga.url, &book_id).await?
        } else {
            chapters
        };
        let mut updated = if fetch_details {
            details.unwrap_or(manga)
        } else {
            manga
        };
        if fetch_details {
            updated.initialized = true;
        }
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
        let manga_url = manga.map(|m| format!("{}/content/{}", self.config.base_url, m.url));
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            let slug = chapter
                .memo
                .get("slug")
                .and_then(Value::as_str)
                .ok_or_else(|| SourceError::Other("missing chapter slug".to_owned()))?;
            chapter_urls.push(Some(format!(
                "{}/content/{slug}/{}",
                self.config.base_url, chapter.url
            )));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let data = SerovalValue::Object(vec![
            ("id".to_owned(), SerovalValue::String(chapter.url.clone())),
            ("createView".to_owned(), SerovalValue::Bool(false)),
        ]);
        let mut pages = self
            .server_fn::<ChapterPagesDto>(FN_CHAPTER, &data)
            .await?
            .pages;
        pages.sort_by_key(|p| p.index);
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(idx, page)| Page {
                index: i32::try_from(idx).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.image),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let prefs = self.prefs()?;
        let dedupe_summary = if prefs.dedupe {
            "Одна глава на номер, по предпочитаемым командам"
        } else {
            "Главы всех команд"
        };
        let delay_summary = if prefs.delay {
            "Главы новее 4 дней скрыты"
        } else {
            "Показываются все главы"
        };
        Ok(vec![
            Preference::ListPreference {
                key: Some(PREF_TITLE_LANGUAGE.to_owned()),
                title: Some("Язык названий".to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(prefs.title_language),
                default: Some("ru".to_owned()),
                entries: vec![
                    "Русский".to_owned(),
                    "Английский".to_owned(),
                    "Оригинальный".to_owned(),
                ],
                entry_values: vec!["ru".to_owned(), "en".to_owned(), "original".to_owned()],
            },
            Preference::SwitchPreference {
                key: Some(PREF_DEDUPE.to_owned()),
                title: Some("Одна версия каждой главы".to_owned()),
                summary: Some(dedupe_summary.to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(prefs.dedupe),
                default: false,
            },
            Preference::EditTextPreference {
                key: Some(PREF_PREFERRED_GROUPS.to_owned()),
                title: Some("Предпочитаемые команды".to_owned()),
                summary: Some(
                    "Через запятую, по порядку. Если ни одной нет, остаётся ветка, которую сайт показывает первой"
                        .to_owned(),
                ),
                visible: true,
                enabled: prefs.dedupe,
                current_value: Some(prefs.preferred_groups),
                default: Some(String::new()),
                dialog_title: Some("Предпочитаемые команды".to_owned()),
                dialog_message: None,
                text: None,
            },
            Preference::EditTextPreference {
                key: Some(PREF_BLOCKED_GROUPS.to_owned()),
                title: Some("Скрытые команды".to_owned()),
                summary: Some("Через запятую. Главы этих команд не показываются".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(prefs.blocked_groups),
                default: Some(String::new()),
                dialog_title: Some("Скрытые команды".to_owned()),
                dialog_message: None,
                text: None,
            },
            Preference::SwitchPreference {
                key: Some(PREF_DELAY.to_owned()),
                title: Some("Скрывать главы".to_owned()),
                summary: Some(delay_summary.to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(prefs.delay),
                default: false,
            },
        ])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        {
            let mut prefs = self
                .prefs
                .lock()
                .map_err(|_error| SourceError::Other("prefs lock poisoned".to_owned()))?;
            match (position, value) {
                (0, PrefValue::Text(val)) => prefs.title_language = val,
                (1, PrefValue::Bool(val)) => prefs.dedupe = val,
                (2, PrefValue::Text(val)) => prefs.preferred_groups = val,
                (3, PrefValue::Text(val)) => prefs.blocked_groups = val,
                (4, PrefValue::Bool(val)) => prefs.delay = val,
                _ => {}
            }
        }
        self.preferences().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::BranchDto;

    #[test]
    fn xor_image_detection_and_decryption() {
        assert!(is_xor_image(
            "https://static.inuko.me/chapters/abc/94d06fd7-7142-x48f-98a6-b11b374ca46d.jpeg"
        ));
        assert!(!is_xor_image(
            "https://static.inuko.me/chapters/abc/94d06fd7-7142-448f-98a6-b11b374ca46d.jpeg"
        ));
        assert!(!is_xor_image(
            "https://example.com/chapters/abc/94d06fd7-7142-x48f-98a6-b11b374ca46d.jpeg"
        ));

        let original = b"hello world, inkstory xor test!".to_vec();
        let mut buf = original.clone();
        xor_in_place(&mut buf, IMAGE_KEY);
        assert_ne!(buf, original);
        xor_in_place(&mut buf, IMAGE_KEY);
        assert_eq!(buf, original);
    }

    #[test]
    fn chapter_dedupe_blocking_and_delay() {
        let make = |id: &str, num: f64, branch: &str, group: &str, created: &str| ChapterDto {
            id: id.to_owned(),
            title: format!("Ch {num}"),
            number: num,
            volume: Some(1.0),
            created_at: created.to_owned(),
            branch_id: branch.to_owned(),
            publisher_names: Some(group.to_owned()),
        };
        let list = ChapterListDto {
            branches: vec![
                BranchDto {
                    id: "b1".to_owned(),
                },
                BranchDto {
                    id: "b2".to_owned(),
                },
            ],
            chapters: vec![
                make("c1", 2.0, "b2", "Team B", "2026-01-01T00:00:00.000Z"),
                make("c2", 2.0, "b1", "Team A", "2026-01-01T00:00:00.000Z"),
                make("c3", 1.0, "b1", "Blocked Team", "2026-01-01T00:00:00.000Z"),
                make("c4", 3.0, "b1", "Team A", "2026-01-10T00:00:00.000Z"),
            ],
        };
        let prefs = Prefs {
            dedupe: true,
            preferred_groups: "team b".to_owned(),
            blocked_groups: "blocked team".to_owned(),
            delay: true,
            ..Prefs::default()
        };
        let now = chrono::DateTime::parse_from_rfc3339("2026-01-12T00:00:00.000Z")
            .unwrap()
            .timestamp_millis();
        let result = filter_chapters(list, "slug", &prefs, now);
        assert_eq!(result.len(), 1);
        assert_eq!(result.first().unwrap().url, "c1");
    }
}
