#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::{Datelike, NaiveDate};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc::Sender;

use crate::dto::{
    BrowseResponse, Download, FilterOption, FilterSection, Record, Rights, SearchResponse, Series,
    SeriesBook, SeriesBooks,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.dcuniverseinfinite.com";
const CONSUMER_KEY: &str = "DA59dtVXYLxajktV";
const DOC_TYPE: &str = "comicseries";
const MEMO_SLUG: &str = "slug";
const BOOK_TYPES: &[&str] = &["issue", "volume", "omnibus"];
const TRENDING_KEY: &str = "data_driven_tags";
const TRENDING_VALUE: &str = "Trending";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

static ISSUE_NUMBER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"[0-9]+(\.[0-9]+)?").ok());

pub struct SortOption {
    pub name: &'static str,
    pub field: &'static str,
    pub direction: &'static str,
}

pub const SORTS: &[SortOption] = &[
    SortOption {
        name: "Newest",
        field: "first_released",
        direction: "desc",
    },
    SortOption {
        name: "Recently updated",
        field: "last_released",
        direction: "desc",
    },
    SortOption {
        name: "Oldest",
        field: "first_released",
        direction: "asc",
    },
    SortOption {
        name: "Title A-Z",
        field: "title",
        direction: "asc",
    },
    SortOption {
        name: "Title Z-A",
        field: "title",
        direction: "desc",
    },
];

pub struct DCUniverseInfinite {
    info: SourceInfo,
    net: Net,
    now: Clock,
    sections: Mutex<Option<Vec<FilterSection>>>,
}

impl DCUniverseInfinite {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 3_029_240_658_650_136_439,
                name: "DC Universe Infinite".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("DC Universe Infinite ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            sections: Mutex::new(None),
        }
    }

    fn api_url() -> String {
        format!("{BASE_URL}/api")
    }

    fn request(request: Request) -> Request {
        request.header("x-consumer-key", CONSUMER_KEY)
    }

    async fn get_json<T: for<'de> Deserialize<'de>>(&self, url: String) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Self::request(Request::get(url)))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn post_json<T: for<'de> Deserialize<'de>>(
        &self,
        url: String,
        body: String,
    ) -> Result<T, SourceError> {
        let request = Self::request(
            Request::post(url, body.into_bytes()).header("Content-Type", "application/json"),
        );
        let response = self.net.send(request).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    fn current_year(&self) -> i32 {
        chrono::DateTime::from_timestamp_millis((self.now)()).map_or(0, |date| date.year())
    }

    fn year_values(&self) -> Vec<String> {
        let current = self.current_year();
        let mut values = vec!["Any".to_owned()];
        let mut year = current;
        while year >= 1935 {
            values.push(year.to_string());
            year -= 1;
        }
        values
    }

    fn sections_snapshot(&self) -> Option<Vec<FilterSection>> {
        self.sections.lock().ok().and_then(|guard| guard.clone())
    }

    fn filter_list(&self, sections: Option<&[FilterSection]>) -> Vec<Filter> {
        let mut list = vec![Filter::Select {
            name: "Sort by".to_owned(),
            values: SORTS.iter().map(|sort| sort.name.to_owned()).collect(),
            default: 0,
        }];
        if let Some(sections) = sections {
            for section in sections {
                let mut values = vec!["All".to_owned()];
                values.extend(section.options.iter().map(|option| option.name.clone()));
                list.push(Filter::Select {
                    name: section.name.clone(),
                    values,
                    default: 0,
                });
            }
        }
        let years = self.year_values();
        list.push(Filter::Select {
            name: "First released from".to_owned(),
            values: years.clone(),
            default: 0,
        });
        list.push(Filter::Select {
            name: "First released to".to_owned(),
            values: years,
            default: 0,
        });
        if sections.is_none() {
            list.push(Filter::Separator {
                name: String::new(),
            });
            list.push(Filter::Header {
                name: FILTER_HINT.to_owned(),
            });
        }
        list
    }

    async fn fetch_filter_data(&self) -> Result<Vec<FilterSection>, SourceError> {
        let browse: BrowseResponse = self
            .get_json(format!(
                "{}/5/2/homepage/browsecomics_v3?trans=en",
                Self::api_url()
            ))
            .await?;
        let mut sections: Vec<FilterSection> = Vec::new();
        let Some(item) = browse.collection_items.into_iter().next() else {
            return Ok(sections);
        };
        for set in item.item.metadata.filter_sets.into_values() {
            for section in set.browse_filter_sections {
                if section.document_type.as_deref() != Some(DOC_TYPE) {
                    continue;
                }
                if sections.iter().any(|known| known.name == section.name) {
                    continue;
                }
                sections.push(FilterSection {
                    name: section.name,
                    options: section_options(section.browse_filters),
                });
            }
        }
        sections.retain(|section| !section.options.is_empty());
        Ok(sections)
    }

    fn series_filters(
        filters: &[FilterChange],
        sections: Option<&[FilterSection]>,
    ) -> Vec<(String, Value)> {
        let mut out: Vec<(String, Value)> = Vec::new();
        for change in filters {
            let Some(state) = change
                .select_state
                .and_then(|state| usize::try_from(state).ok())
            else {
                continue;
            };
            let Some(sections) = sections else {
                continue;
            };
            let Some(section) = change
                .position
                .checked_sub(1)
                .and_then(|index| usize::try_from(index).ok())
                .and_then(|index| sections.get(index))
            else {
                continue;
            };
            let Some(option) = state
                .checked_sub(1)
                .and_then(|index| section.options.get(index))
            else {
                continue;
            };
            out.push((option.key.clone(), Value::String(option.value.clone())));
        }
        out
    }

    fn selected_sort(filters: &[FilterChange]) -> usize {
        filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .filter(|state| *state < SORTS.len())
            .unwrap_or(0)
    }

    fn selected_year(&self, filters: &[FilterChange], position: i32) -> Option<i32> {
        let state = filters
            .iter()
            .find(|change| change.position == position)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())?;
        let current = self.current_year();
        let year = current.checked_sub(i32::try_from(state).ok()?.checked_sub(1)?)?;
        (year >= 1935).then_some(year)
    }

    async fn search_page(
        &self,
        page: i32,
        query: Option<&str>,
        sort: &SortOption,
        filters: &[FilterChange],
        trending_only: bool,
    ) -> Result<MangasPage, SourceError> {
        let sections = self.sections_snapshot();
        let mut series_filters = Self::series_filters(filters, sections.as_deref());
        if trending_only {
            series_filters.retain(|(key, _)| key != TRENDING_KEY);
            series_filters.push((
                TRENDING_KEY.to_owned(),
                Value::String(TRENDING_VALUE.to_owned()),
            ));
        }
        let section_count = sections.as_ref().map_or(0, |sections| {
            i32::try_from(sections.len()).unwrap_or(i32::MAX)
        });
        let year_from = self.selected_year(filters, section_count + 1);
        let year_to = self.selected_year(filters, section_count + 2);
        if year_from.is_some() || year_to.is_some() {
            series_filters.push(("first_released".to_owned(), date_range(year_from, year_to)));
        }
        let body = search_body(page, query, sort, &series_filters);
        let result: SearchResponse = self
            .post_json(format!("{}/search_proxy/1/search", Self::api_url()), body)
            .await?;
        let info = result.info.values().next();
        let current = info.map_or(1, |info| info.current_page);
        let pages = info.map_or(1, |info| info.num_pages);
        let items = result.records.into_values().next().unwrap_or_default();
        Ok(MangasPage {
            mangas: items.iter().map(record_to_manga).collect(),
            has_next_page: current < pages,
        })
    }

    async fn fetch_series(&self, uuid: &str) -> Result<Series, SourceError> {
        self.get_json(format!(
            "{}/comics/1/series/{uuid}/?trans=en",
            Self::api_url()
        ))
        .await
    }

    async fn fetch_books_page(
        &self,
        uuid: &str,
        book_type: &str,
        page: i32,
    ) -> Result<SeriesBooks, SourceError> {
        self.get_json(format!(
            "{}/comics/1/series/{uuid}/books/{book_type}?page={page}&trans=en",
            Self::api_url()
        ))
        .await
    }

    async fn fetch_all_books(
        &self,
        uuid: &str,
        book_type: &str,
    ) -> Result<Vec<SeriesBook>, SourceError> {
        let mut result = self.fetch_books_page(uuid, book_type, 1).await?;
        let mut books = std::mem::take(&mut result.values);
        let mut page = 1;
        while page < result.num_pages {
            page += 1;
            result = self.fetch_books_page(uuid, book_type, page).await?;
            if result.values.is_empty() {
                break;
            }
            books.extend(result.values);
        }
        Ok(books)
    }

    async fn fetch_download(
        &self,
        page: i32,
        quality: &str,
        jwt: Option<&str>,
    ) -> Result<Response, SourceError> {
        let mut request = Self::request(Request::get(format!(
            "{}/comics/1/book/download/?page={page}&quality={quality}&trans=en",
            Self::api_url()
        )));
        if let Some(jwt) = jwt {
            request = request.header("x-auth-jwt", jwt);
        }
        self.net.send(request).await
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!(
            "{BASE_URL}/comics/book/{}/{}/c/reader",
            memo_slug(&chapter.memo),
            chapter.url
        )
    }

    fn manga_url(manga: &SManga) -> String {
        format!(
            "{BASE_URL}/comics/series/{}/{}",
            memo_slug(&manga.memo),
            manga.url
        )
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Self::request(Request::get(url)))
            .await?
            .success()?
            .into_fetched())
    }
}

fn section_options(filters: Vec<dto::BrowseFilter>) -> Vec<FilterOption> {
    let mut options = Vec::new();
    for filter in filters {
        let [search] = filter.search.as_slice() else {
            continue;
        };
        if search.kind.as_deref() == Some("range") {
            continue;
        }
        let Some(value) = search.value.as_ref().filter(|value| !value.is_empty()) else {
            continue;
        };
        options.push(FilterOption {
            name: filter.name,
            key: search.key.clone(),
            value: value.clone(),
        });
    }
    options
}

fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned())
}

fn json_value(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".to_owned())
}

fn date_range(from: Option<i32>, to: Option<i32>) -> Value {
    let mut map = serde_json::Map::new();
    map.insert("type".to_owned(), Value::String("range".to_owned()));
    if let Some(year) = from {
        map.insert("from".to_owned(), Value::String(format!("{year}-01-01")));
    }
    if let Some(year) = to {
        map.insert("to".to_owned(), Value::String(format!("{year}-12-31")));
    }
    Value::Object(map)
}

fn search_body(
    page: i32,
    query: Option<&str>,
    sort: &SortOption,
    series_filters: &[(String, Value)],
) -> String {
    let mut body = format!("{{\"page\":{page},\"per_page\":20,\"document_types\":[\"{DOC_TYPE}\"]");
    if let Some(query) = query.filter(|query| !query.trim().is_empty()) {
        body.push_str(",\"q\":");
        body.push_str(&json_string(query));
    }
    body.push_str(",\"filters\":{\"");
    body.push_str(DOC_TYPE);
    body.push_str("\":{");
    for (index, (key, value)) in series_filters.iter().enumerate() {
        if index > 0 {
            body.push(',');
        }
        body.push_str(&json_string(key));
        body.push(':');
        body.push_str(&json_value(value));
    }
    body.push_str("}},\"sort_field\":{\"");
    body.push_str(DOC_TYPE);
    body.push_str("\":");
    body.push_str(&json_string(sort.field));
    body.push_str("},\"sort_direction\":{\"");
    body.push_str(DOC_TYPE);
    body.push_str("\":");
    body.push_str(&json_string(sort.direction));
    body.push_str("},\"apply_transform\":true}");
    body
}

fn memo_slug(memo: &serde_json::Map<String, Value>) -> String {
    memo.get(MEMO_SLUG)
        .and_then(Value::as_str)
        .unwrap_or("comic")
        .to_owned()
}

fn slug_memo(slug: Option<&str>) -> serde_json::Map<String, Value> {
    let mut memo = serde_json::Map::new();
    if let Some(slug) = slug {
        memo.insert(MEMO_SLUG.to_owned(), Value::String(slug.to_owned()));
    }
    memo
}

fn thumbnail_url(base_asset_url: Option<&str>) -> Option<String> {
    base_asset_url.map(|url| format!("{url}/box.jpg?w=600&auto=format,compress"))
}

fn base_manga(url: &str, slug: Option<&str>, title: String) -> SManga {
    SManga {
        url: url.to_owned(),
        title: Some(title),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        thumbnail_url: None,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: slug_memo(slug),
    }
}

fn record_to_manga(record: &Record) -> SManga {
    SManga {
        thumbnail_url: thumbnail_url(record.base_asset_url.as_deref()),
        description: record.description.clone(),
        ..base_manga(
            &record.uuid,
            record.slug.as_deref(),
            record.title.clone().unwrap_or_default(),
        )
    }
}

fn series_to_manga(series: &Series, books: &[&SeriesBook]) -> SManga {
    let genre = series
        .tags
        .iter()
        .filter(|tag| {
            !tag.categories
                .iter()
                .any(|category| category.eq_ignore_ascii_case("Data Driven"))
        })
        .filter_map(|tag| tag.name.clone())
        .chain(
            series
                .age_rating
                .as_ref()
                .filter(|rating| !rating.trim().is_empty())
                .cloned(),
        )
        .collect::<Vec<_>>()
        .join(", ");
    SManga {
        thumbnail_url: thumbnail_url(series.base_asset_url.as_deref()),
        description: series.description.clone(),
        genre: Some(genre),
        status: 0,
        author: creator_names(books, true),
        artist: creator_names(books, false),
        initialized: true,
        ..base_manga(&series.uuid, series.slug.as_deref(), series.title.clone())
    }
}

fn creator_names(books: &[&SeriesBook], authors: bool) -> Option<String> {
    let mut names: Vec<&str> = Vec::new();
    for book in books {
        let creators = if authors {
            &book.authors
        } else {
            &book.pencillers
        };
        for creator in creators {
            if let Some(name) = creator.name.as_deref()
                && !names.contains(&name)
            {
                names.push(name);
            }
        }
    }
    (!names.is_empty()).then(|| names.into_iter().take(5).collect::<Vec<_>>().join(", "))
}

fn iso_date_ms(raw: Option<&str>) -> i64 {
    let Some(text) = raw else {
        return 0;
    };
    let head: String = text.chars().take(10).collect();
    NaiveDate::parse_from_str(&head, "%Y-%m-%d").map_or(0, |date| {
        date.and_hms_opt(0, 0, 0)
            .map_or(0, |time| time.and_utc().timestamp_millis())
    })
}

fn issue_number(book: &SeriesBook, book_type: &str) -> f32 {
    if book_type != "issue" {
        return -1.0;
    }
    book.issue_number
        .as_deref()
        .and_then(|number| {
            ISSUE_NUMBER_RE
                .as_ref()?
                .find(number)
                .map(|found| found.as_str().to_owned())
        })
        .and_then(|found| found.parse::<f32>().ok())
        .unwrap_or(-1.0)
}

fn book_type_label(book_type: &str) -> String {
    match book_type {
        "issue" => "Issues".to_owned(),
        "volume" => "Volumes".to_owned(),
        "omnibus" => "Omnibus".to_owned(),
        other => {
            let mut chars = other.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().collect::<String>() + chars.as_str()
            })
        }
    }
}

fn book_to_chapter(book: &SeriesBook, book_type: &str) -> SChapter {
    let name = book.title.clone().unwrap_or_else(|| {
        book.issue_number
            .as_ref()
            .map_or_else(|| "Issue".to_owned(), |number| format!("Issue #{number}"))
    });
    SChapter {
        url: book.uuid.clone(),
        name,
        chapter_number: issue_number(book, book_type),
        scanlator: Some(book_type_label(book_type)),
        date_upload: iso_date_ms(
            book.publish_date
                .as_deref()
                .or(book.release_date.as_deref()),
        ),
        memo: slug_memo(book.slug.as_deref()),
    }
}

fn books_to_chapters(books: &[SeriesBook], book_type: &str) -> Vec<SChapter> {
    let mut chapters: Vec<SChapter> = books
        .iter()
        .map(|book| book_to_chapter(book, book_type))
        .collect();
    if book_type == "issue" {
        chapters.sort_by(|left, right| {
            left.chapter_number
                .partial_cmp(&right.chapter_number)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }
    chapters.reverse();
    chapters
}

fn decode_jwt_payload(jwt: &str) -> Result<String, SourceError> {
    use base64::Engine;
    let payload = jwt.split('.').nth(1).unwrap_or(jwt);
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(payload))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    String::from_utf8(bytes).map_err(|error| SourceError::Other(error.to_string()))
}

#[async_trait]
impl Source for DCUniverseInfinite {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(sections) = self.sections_snapshot() {
            return Ok(self.filter_list(Some(&sections)));
        }
        match self.fetch_filter_data().await {
            Ok(sections) => {
                if let Ok(mut guard) = self.sections.lock() {
                    *guard = Some(sections.clone());
                }
                Ok(self.filter_list(Some(&sections)))
            }
            Err(_) => Ok(self.filter_list(None)),
        }
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_page(page, None, &SORTS[1], &[], true).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_page(page, None, &SORTS[1], &[], false).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = &SORTS[Self::selected_sort(filters)];
        self.search_page(
            page,
            Some(query).filter(|query| !query.trim().is_empty()),
            sort,
            filters,
            false,
        )
        .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let series = self.fetch_series(&manga.url).await?;
        let mut types: Vec<&str> = BOOK_TYPES
            .iter()
            .copied()
            .filter(|book_type| series.num_books.get(*book_type).copied().unwrap_or(0) > 0)
            .collect();
        types.sort_by_key(|book_type| {
            BOOK_TYPES
                .iter()
                .position(|known| known == book_type)
                .unwrap_or(BOOK_TYPES.len())
        });
        let mut books_by_type: Vec<(&str, Vec<SeriesBook>)> = Vec::new();
        if fetch_chapters {
            for book_type in types {
                let books = self.fetch_all_books(&manga.url, book_type).await?;
                books_by_type.push((book_type, books));
            }
        } else if let Some(book_type) = types.first() {
            let page = self.fetch_books_page(&manga.url, book_type, 1).await?;
            books_by_type.push((book_type, page.values));
        }
        let books: Vec<&SeriesBook> = books_by_type
            .iter()
            .flat_map(|(_, books)| books.iter())
            .collect();
        let details = series_to_manga(&series, &books);
        let chapter_list = if fetch_chapters {
            books_by_type
                .iter()
                .flat_map(|(book_type, books)| books_to_chapters(books, book_type))
                .collect()
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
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
        let jwt_url = format!(
            "{}/5/1/rights/comic/{}?trans=en",
            Self::api_url(),
            chapter.url
        );
        let response = self.net.send(Self::request(Request::get(jwt_url))).await?;
        if response.code == 401 || response.code == 403 {
            return Err(SourceError::Io {
                host_unreachable: false,
            });
        }
        let response = response.success()?;
        let jwt: String = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let payload = decode_jwt_payload(&jwt)?;
        let rights: Rights = serde_json::from_str(&payload)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        if !rights.rights.can_read {
            return Err(SourceError::Io {
                host_unreachable: false,
            });
        }
        let quality = if rights.rights.hd_available {
            let hd = self.fetch_download(1, "HD", Some(&jwt)).await?;
            if (200..300).contains(&hd.code) {
                "HD"
            } else {
                "SD"
            }
        } else {
            "SD"
        };
        let mut current: Download = serde_json::from_slice(
            &self
                .fetch_download(1, quality, Some(&jwt))
                .await?
                .success()?
                .body,
        )
        .map_err(|error| SourceError::Other(error.to_string()))?;
        let mut images: Vec<String> = Vec::new();
        let mut page_num = 1;
        loop {
            for image in &current.images {
                if let Some(url) = image.signed_url.as_deref() {
                    images.push(format!(
                        "{url}#{}{}{}{}",
                        current.uuid, image.page_number, current.job_id, current.format
                    ));
                }
            }
            if page_num >= current.num_pages {
                break;
            }
            page_num += 1;
            current = serde_json::from_slice(
                &self
                    .fetch_download(page_num, quality, Some(&jwt))
                    .await?
                    .success()?
                    .body,
            )
            .map_err(|error| SourceError::Other(error.to_string()))?;
        }
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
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
        let url = self.image_url(page).await?;
        let bare = url.split('#').next().unwrap_or_default();
        let fetched = self.fetch_to_file(bare).await?;
        if let Some(sender) = progress {
            let _ = sender.send(100).await;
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

    fn clock() -> Clock {
        Arc::new(|| 1_796_612_099_780)
    }

    #[test]
    fn current_year_follows_the_injected_clock() {
        let source = DCUniverseInfinite::new("en", Net::Tape(String::new().into()), clock());
        assert_eq!(source.current_year(), 2026);
        let years = source.year_values();
        assert_eq!(years.first().map(String::as_str), Some("Any"));
        assert_eq!(years.get(1).map(String::as_str), Some("2026"));
        assert_eq!(years.get(2).map(String::as_str), Some("2025"));
        assert_eq!(years.last().map(String::as_str), Some("1935"));
        assert_eq!(years.len(), 1 + 2026 - 1935 + 1);
    }

    #[test]
    fn builds_the_popular_search_body() {
        let filters = vec![(
            TRENDING_KEY.to_owned(),
            Value::String(TRENDING_VALUE.to_owned()),
        )];
        let body = search_body(1, None, &SORTS[1], &filters);
        assert_eq!(
            body,
            r#"{"page":1,"per_page":20,"document_types":["comicseries"],"filters":{"comicseries":{"data_driven_tags":"Trending"}},"sort_field":{"comicseries":"last_released"},"sort_direction":{"comicseries":"desc"},"apply_transform":true}"#
        );
    }

    #[test]
    fn builds_a_query_search_body_with_the_default_sort() {
        let body = search_body(2, Some("love"), &SORTS[0], &[]);
        assert_eq!(
            body,
            r#"{"page":2,"per_page":20,"document_types":["comicseries"],"q":"love","filters":{"comicseries":{}},"sort_field":{"comicseries":"first_released"},"sort_direction":{"comicseries":"desc"},"apply_transform":true}"#
        );
    }

    #[test]
    fn builds_a_year_range_filter() {
        let value = date_range(Some(2020), None);
        assert_eq!(
            value,
            serde_json::json!({"type": "range", "from": "2020-01-01"})
        );
        let value = date_range(None, Some(1999));
        assert_eq!(
            value,
            serde_json::json!({"type": "range", "to": "1999-12-31"})
        );
    }

    #[test]
    fn parses_issue_numbers() {
        let mut book = SeriesBook {
            uuid: String::new(),
            slug: None,
            title: None,
            issue_number: Some("12.5".to_owned()),
            publish_date: None,
            release_date: None,
            authors: Vec::new(),
            pencillers: Vec::new(),
        };
        assert!((issue_number(&book, "issue") - 12.5).abs() < f32::EPSILON);
        book.issue_number = Some("Annual 1".to_owned());
        assert!((issue_number(&book, "issue") - 1.0).abs() < f32::EPSILON);
        book.issue_number = Some("7".to_owned());
        assert!((issue_number(&book, "volume") + 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn parses_iso_dates_and_keeps_the_first_ten_chars() {
        assert_eq!(iso_date_ms(Some("2026-11-02")), 1_793_577_600_000);
        assert_eq!(iso_date_ms(Some("2026-11-02T14:00:00Z")), 1_793_577_600_000);
        assert_eq!(iso_date_ms(None), 0);
        assert_eq!(iso_date_ms(Some("nonsense")), 0);
    }

    #[test]
    fn labels_book_types_and_builds_chapters() {
        assert_eq!(book_type_label("issue"), "Issues");
        assert_eq!(book_type_label("magazine"), "Magazine");
        let book = SeriesBook {
            uuid: "uuid".to_owned(),
            slug: Some("slug".to_owned()),
            title: None,
            issue_number: Some("3".to_owned()),
            publish_date: Some("2026-11-30".to_owned()),
            release_date: None,
            authors: Vec::new(),
            pencillers: Vec::new(),
        };
        let chapter = book_to_chapter(&book, "issue");
        assert_eq!(chapter.name, "Issue #3");
        assert_eq!(chapter.url, "uuid");
        assert_eq!(chapter.memo.get("slug"), Some(&Value::from("slug")));
        assert_eq!(chapter.date_upload, 1_795_996_800_000);
    }
}
