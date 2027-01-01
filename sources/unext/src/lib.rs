#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const API_URL: &str = "https://cc.unext.jp";
const BASE_URL: &str = "https://video.unext.jp";
const SOURCE_ID: i64 = 1_896_940_876_613_282_856;
const PREF_HIDE_LOCKED: &str = "HIDE_PAID";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/153.0.0.0 Safari/537.36";

const POPULAR_QUERY_HASH: &str = "1e1e84fd9b5718c37ef030ea8230bbf9ddd1e5b86f5b8ce2c224b3704f0468ec";
const LATEST_QUERY_HASH: &str = "0570a586caa9869bd5eb0b05a59bdfec853f92dc6cf280ebd583df2cc93e1c21";
const SEARCH_QUERY_HASH: &str = "2ec7804350bf993678c92a5d79f20812b3b0d5b38aaba2603c9dd291c6df927e";
const DETAILS_QUERY_HASH: &str = "99f21ebea20b64b11ef5d3b811c2b3fa5b4dbd8c5d2933baadf9c26fc60b35d1";
const CHAPTER_LIST_QUERY_HASH: &str =
    "66f0c600259b82a4826fba7be2ace33726f3ec09735e65a421f8f602b481487d";
const PLAYLIST_QUERY_HASH: &str =
    "f8a851c14ec61eb42dff966570b2ad49f86eeec7f39d2d32ab0ec58cad268fc1";

pub struct Unext {
    info: SourceInfo,
    net: Net,
    hide_locked: Mutex<bool>,
}

#[derive(Deserialize)]
struct Envelope<T> {
    #[serde(default)]
    data: Option<T>,
    #[serde(default)]
    errors: Option<Vec<GraphQlError>>,
}

#[derive(Deserialize)]
struct GraphQlError {
    #[serde(default)]
    message: String,
}

#[derive(Deserialize)]
struct PageInfo {
    page: i32,
    pages: i32,
}

#[derive(Deserialize)]
struct BookList {
    books: Vec<BookSakuhin>,
    #[serde(rename = "pageInfo")]
    page_info: PageInfo,
}

#[derive(Deserialize)]
struct PopularResponse {
    #[serde(rename = "bookRanking")]
    ranking: BookRanking,
}

#[derive(Deserialize)]
struct BookRanking {
    books: Vec<RankingEntry>,
    #[serde(rename = "pageInfo")]
    page_info: PageInfo,
}

#[derive(Deserialize)]
struct RankingEntry {
    #[serde(rename = "bookSakuhin")]
    book: BookSakuhin,
}

#[derive(Deserialize)]
struct LatestResponse {
    #[serde(rename = "webfront_newBooks")]
    new_books: BookList,
}

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(rename = "webfront_bookFreewordSearch")]
    search: BookList,
}

#[derive(Deserialize)]
struct DetailsResponse {
    #[serde(rename = "bookTitle")]
    book_title: BookSakuhin,
}

#[derive(Deserialize)]
struct ChapterListResponse {
    #[serde(rename = "bookTitle_books")]
    books: Option<BookTitleBooks>,
}

#[derive(Deserialize)]
struct BookTitleBooks {
    books: Vec<Book>,
}

#[derive(Deserialize)]
struct BookSakuhin {
    #[serde(rename = "sakuhinCode")]
    sakuhin_code: String,
    name: String,
    book: BookInfo,
    #[serde(default)]
    detail: Option<Detail>,
    #[serde(default, rename = "isCompleted")]
    is_completed: Option<bool>,
    #[serde(default, rename = "subgenreTagList")]
    tags: Option<Vec<SubgenreTag>>,
}

#[derive(Deserialize)]
struct Detail {
    #[serde(default)]
    introduction: Option<String>,
}

#[derive(Deserialize)]
struct SubgenreTag {
    name: String,
}

#[derive(Deserialize)]
struct BookInfo {
    #[serde(default)]
    thumbnail: Option<Thumbnail>,
    #[serde(default)]
    credits: Option<Vec<Credit>>,
}

#[derive(Deserialize)]
struct Thumbnail {
    #[serde(default)]
    standard: Option<String>,
}

#[derive(Deserialize)]
struct Credit {
    #[serde(default, rename = "penName")]
    pen_name: Option<String>,
    #[serde(default, rename = "bookAuthorType")]
    author_type: Option<String>,
}

#[derive(Deserialize)]
struct Book {
    code: String,
    name: String,
    #[serde(default, rename = "publicStartDateTime")]
    public_start: Option<String>,
    #[serde(default, rename = "isFree")]
    is_free: Option<bool>,
    #[serde(default, rename = "isPurchased")]
    is_purchased: Option<bool>,
    #[serde(default, rename = "bookNo")]
    number: Option<i32>,
    #[serde(default, rename = "rightsExpirationDatetime")]
    rights_expiration: Option<String>,
    #[serde(default, rename = "bookContent")]
    content: Option<BookContent>,
}

#[derive(Deserialize)]
struct BookContent {
    #[serde(default, rename = "mainBookFile")]
    main_file: Option<BookFile>,
}

#[derive(Deserialize)]
struct BookFile {
    code: String,
}

#[derive(Deserialize)]
struct PlaylistResponse {
    #[serde(default)]
    data: Option<PlaylistData>,
    #[serde(default)]
    errors: Option<Vec<ApiError>>,
}

#[derive(Deserialize)]
struct PlaylistData {
    #[serde(default, rename = "webfront_bookPlaylistUrl")]
    playlist: Option<Playlist>,
}

#[derive(Deserialize)]
struct Playlist {
    #[expect(dead_code, reason = "kept for parity with the license handshake")]
    #[serde(rename = "playToken")]
    play_token: String,
    #[expect(dead_code, reason = "kept for parity with the license handshake")]
    #[serde(rename = "licenseUrl")]
    license_url: String,
}

#[derive(Deserialize)]
struct ApiError {
    #[serde(default)]
    extensions: Option<ApiErrorExtensions>,
}

#[derive(Deserialize)]
struct ApiErrorExtensions {
    #[serde(default)]
    code: Option<String>,
}

impl BookSakuhin {
    fn to_smanga(&self) -> SManga {
        let author = self.book.credits.as_ref().map(|credits| {
            credits
                .iter()
                .filter_map(|credit| {
                    credit.pen_name.as_ref().map(|pen_name| {
                        if credit
                            .author_type
                            .as_ref()
                            .is_some_and(|kind| !kind.is_empty())
                        {
                            format!(
                                "{}: {pen_name}",
                                credit.author_type.as_deref().unwrap_or_default()
                            )
                        } else {
                            pen_name.clone()
                        }
                    })
                })
                .collect::<Vec<_>>()
                .join(", ")
        });
        SManga {
            url: self.sakuhin_code.clone(),
            title: Some(self.name.clone()),
            thumbnail_url: self
                .book
                .thumbnail
                .as_ref()
                .and_then(|thumbnail| thumbnail.standard.as_ref())
                .map(|standard| format!("https://{standard}")),
            author,
            artist: None,
            description: self
                .detail
                .as_ref()
                .and_then(|detail| detail.introduction.clone()),
            genre: self.tags.as_ref().map(|tags| {
                tags.iter()
                    .map(|tag| tag.name.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            }),
            status: if self.is_completed == Some(true) {
                2
            } else {
                1
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

impl Book {
    fn is_locked(&self) -> bool {
        self.is_free != Some(true)
            && self.is_purchased != Some(true)
            && self.rights_expiration.is_none()
    }

    fn to_schapter(&self, sakuhin_code: &str) -> SChapter {
        let lock = if self.is_locked() { "🔒 " } else { "" };
        let mut memo = Map::new();
        memo.insert(
            "sakuhinCode".to_owned(),
            Value::from(sakuhin_code.to_owned()),
        );
        if let Some(code) = self
            .content
            .as_ref()
            .and_then(|content| content.main_file.as_ref())
            .map(|file| file.code.clone())
        {
            memo.insert("bookFileCode".to_owned(), Value::from(code));
        }
        SChapter {
            url: self.code.clone(),
            name: format!("{lock}{}", self.name),
            chapter_number: self.number.map_or(-1.0, |number| {
                f32::from(i16::try_from(number).unwrap_or(i16::MAX))
            }),
            scanlator: None,
            date_upload: self.public_start.as_deref().map_or(0, parse_instant),
            memo,
            ..Default::default()
        }
    }
}

fn parse_instant(raw: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(raw).map_or(0, |instant| instant.timestamp_millis())
}

impl Unext {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "U-NEXT".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("U-NEXT ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            hide_locked: Mutex::new(false),
        }
    }

    async fn graphql_get(
        &self,
        operation: &str,
        variables: Option<String>,
        hash: &str,
    ) -> Result<Value, SourceError> {
        let mut url = format!("{API_URL}/?operationName={}", encode_query(operation));
        if let Some(variables) = variables {
            url.push_str("&variables=");
            url.push_str(&encode_query(&variables));
        }
        url.push_str("&extensions=");
        url.push_str(&encode_query(&format!(
            "{{\"persistedQuery\":{{\"version\":1,\"sha256Hash\":{}}}}}",
            json_string(hash)
        )));
        let response = self
            .net
            .send(
                Request::get(url)
                    .header("User-Agent", USER_AGENT)
                    .header("Content-Type", "application/json")
                    .header("Apollographql-Client-Name", "cosmo"),
            )
            .await?
            .success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    fn decode<T: DeserializeOwned>(value: Value) -> Result<T, SourceError> {
        let envelope: Envelope<Value> =
            serde_json::from_value(value).map_err(|error| SourceError::Other(error.to_string()))?;
        let errors = envelope.errors.map_or_else(String::new, |errors| {
            errors
                .into_iter()
                .map(|error| error.message)
                .collect::<Vec<_>>()
                .join("\n")
        });
        if !errors.is_empty() {
            return Err(SourceError::Other(errors));
        }
        let Some(data) = envelope.data else {
            return Err(SourceError::Other(
                "GraphQL response is missing the 'data' field".to_owned(),
            ));
        };
        serde_json::from_value(data).map_err(|error| SourceError::Other(error.to_string()))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/book/title/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        let series = chapter
            .memo
            .get("sakuhinCode")
            .and_then(Value::as_str)
            .unwrap_or_default();
        format!("{BASE_URL}/book/view/{series}/{}", chapter.url)
    }
}

fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned())
}

fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let ch = char::from(byte);
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '.' | '_' | '~') {
            out.push(ch);
        } else {
            out.push('%');
            let _formatted = write!(out, "{byte:02X}");
        }
    }
    out
}

#[async_trait]
impl Source for Unext {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let hide_locked = self.hide_locked.lock().is_ok_and(|value| *value);
        Ok(vec![Preference::SwitchPreference {
            key: Some(PREF_HIDE_LOCKED.to_owned()),
            title: Some("Hide Locked Chapters".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(hide_locked),
            default: false,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(value) = value
            && let Ok(mut hidden) = self.hide_locked.lock()
        {
            *hidden = value;
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let variables = format!("{{\"targetCode\":\"D_C_COMIC\",\"page\":{page},\"pageSize\":20}}");
        let value = self
            .graphql_get("cosmo_getBookRanking", Some(variables), POPULAR_QUERY_HASH)
            .await?;
        let response: PopularResponse = Self::decode(value)?;
        Ok(MangasPage {
            mangas: response
                .ranking
                .books
                .iter()
                .map(|entry| entry.book.to_smanga())
                .collect(),
            has_next_page: response.ranking.page_info.page < response.ranking.page_info.pages,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let variables =
            format!("{{\"tagCode\":\"TAG0000014500\",\"page\":{page},\"pageSize\":20}}");
        let value = self
            .graphql_get("cosmo_getNewBooks", Some(variables), LATEST_QUERY_HASH)
            .await?;
        let response: LatestResponse = Self::decode(value)?;
        let books = response.new_books;
        Ok(MangasPage {
            mangas: books.books.iter().map(BookSakuhin::to_smanga).collect(),
            has_next_page: books.page_info.page < books.page_info.pages,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let variables = format!(
            "{{\"query\":{},\"page\":{page},\"pageSize\":20,\"sortOrder\":\"RECOMMEND\"}}",
            json_string(query)
        );
        let value = self
            .graphql_get(
                "cosmo_bookFreewordSearch",
                Some(variables),
                SEARCH_QUERY_HASH,
            )
            .await?;
        let response: SearchResponse = Self::decode(value)?;
        let books = response.search;
        Ok(MangasPage {
            mangas: books.books.iter().map(BookSakuhin::to_smanga).collect(),
            has_next_page: books.page_info.page < books.page_info.pages,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let sakuhin_code = manga
            .url
            .rsplit_once("/book/title/")
            .map_or_else(|| manga.url.clone(), |(_, code)| code.to_owned());
        let hide_locked = self.hide_locked.lock().is_ok_and(|value| *value);

        let details = if fetch_details {
            let variables = format!(
                "{{\"bookSakuhinCode\":{},\"viewBookCode\":\"TOTAL\",\"bookListPageSize\":2,\"bookListChapterPageSize\":5}}",
                json_string(&sakuhin_code)
            );
            let value = self
                .graphql_get("cosmo_bookTitleDetail", Some(variables), DETAILS_QUERY_HASH)
                .await?;
            let response: DetailsResponse = Self::decode(value)?;
            let mut details = response.book_title.to_smanga();
            details.initialized = true;
            details
        } else {
            manga.clone()
        };

        let chapter_list = if fetch_chapters {
            let variables = format!(
                "{{\"bookSakuhinCode\":{},\"booksPage\":1,\"booksPageSize\":9999}}",
                json_string(&sakuhin_code)
            );
            let value = self
                .graphql_get(
                    "cosmo_bookTitleBooks",
                    Some(variables),
                    CHAPTER_LIST_QUERY_HASH,
                )
                .await?;
            let response: ChapterListResponse = Self::decode(value)?;
            let books = response
                .books
                .ok_or_else(|| SourceError::Other("missing chapter list".to_owned()))?;
            let mut list: Vec<SChapter> = books
                .books
                .iter()
                .filter(|book| !hide_locked || !book.is_locked())
                .map(|book| book.to_schapter(&sakuhin_code))
                .collect();
            list.reverse();
            list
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
        let Some(book_file_code) = chapter.memo.get("bookFileCode").and_then(Value::as_str) else {
            return Err(SourceError::Other(
                "This product is not available yet.".to_owned(),
            ));
        };
        let variables = format!("{{\"bookFileCode\":{}}}", json_string(book_file_code));
        let value = self
            .graphql_get(
                "cosmo_getBookPlaylistUrl",
                Some(variables),
                PLAYLIST_QUERY_HASH,
            )
            .await?;
        let response: PlaylistResponse =
            serde_json::from_value(value).map_err(|error| SourceError::Other(error.to_string()))?;
        let playlist = response.data.and_then(|data| data.playlist);
        if playlist.is_none() {
            let code = response
                .errors
                .and_then(|errors| errors.into_iter().next())
                .and_then(|error| error.extensions)
                .and_then(|extensions| extensions.code);
            let message = match code.as_deref() {
                Some("BKE0004103") => "This product can only be read in the U-NEXT app.",
                Some("BKE0000467") => "This service can only be used from Japan.",
                _ => "Log in via WebView and rent or purchase this product to read.",
            };
            return Err(SourceError::Other(message.to_owned()));
        }
        Err(SourceError::Other(
            "Reading U-NEXT books is not supported by this port yet.".to_owned(),
        ))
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_values_use_okhttp_encoding() {
        assert_eq!(encode_query("love"), "love");
        assert_eq!(encode_query("{\"page\":1}"), "%7B%22page%22%3A1%7D");
        assert_eq!(encode_query("cosmo_getBookRanking"), "cosmo_getBookRanking");
    }

    #[test]
    fn chapter_links_use_the_memo_series() {
        let mut memo = Map::new();
        memo.insert("sakuhinCode".to_owned(), Value::from("BSD1"));
        let chapter = SChapter {
            url: "BID1".to_owned(),
            name: "ch".to_owned(),
            chapter_number: 1.0,
            scanlator: None,
            date_upload: 0,
            memo,
            ..Default::default()
        };
        assert_eq!(
            Unext::chapter_url(&chapter),
            "https://video.unext.jp/book/view/BSD1/BID1"
        );
    }
}
