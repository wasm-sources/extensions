#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use aes_gcm::aead::Aead;
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangacix.net";
const SOURCE_ID: i64 = 3_129_679_266_035_695_979;
const AUTH_KEY: &[u8] = b"i4C7R2fXGocdYgFLzCbDlsJjukf8G58b";
const AUTH_PREFIX: &str = "{version}";
const PER_PAGE: i32 = 16;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_UNKNOWN: i32 = 0;

const SORT_VALUES: &[&str; 3] = &["popularity", "created_at", "release_date"];

const KEYWORDS: &[(&str, &str)] = &[
    ("Tarihi", "history"),
    ("Büyü", "magic"),
    ("Spor", "sport"),
    ("İsekai", "isekai"),
    ("Askeri", "military"),
    ("Dedektif", "detective"),
    ("Ölüm", "death"),
    ("Gizli Organizasyon", "secret organization"),
    ("Ecchi", "ecchi"),
    ("Harem", "harem"),
    ("Ters Harem", "reverse harem"),
    ("Vampir", "vampire"),
    ("Kan, vahşet", "blood"),
    ("Shounen", "shounen"),
    ("Shounen Ai", "shounen ai"),
    ("Seinen", "seinen"),
    ("Canavar", "monster"),
    ("Doğaüstü", "supernatural"),
    ("Şeytan", "demon"),
    ("İntikam", "revenge"),
    ("Zaman yolculuğu", "time travel"),
    ("Okul", "school"),
    ("Uzay", "space"),
    ("Shoujo", "shoujo"),
    ("Oyun", "game"),
    ("Samuray", "samurai"),
    ("Ninja", "ninja"),
    ("Yaşamdan Kesitler", "slice of life"),
    ("İş Hayatı", "working life"),
    ("Dövüş Sanatları", "martial arts"),
    ("Yuri", "yuri"),
    ("Yaoi", "yaoi"),
];

#[derive(Deserialize)]
struct TitlesResponseDto {
    pagination: PaginationDto,
}

#[derive(Deserialize)]
struct PaginationDto {
    current_page: i32,
    last_page: i32,
    data: Vec<TitleListItemDto>,
}

#[derive(Deserialize)]
struct TitleListItemDto {
    id: i64,
    name: String,
    poster: Option<String>,
}

#[derive(Deserialize)]
struct LastEpisodesResponseDto {
    current_page: i32,
    last_page: i32,
    data: Vec<LastEpisodeDto>,
}

#[derive(Deserialize)]
struct LastEpisodeDto {
    #[serde(rename = "title_id")]
    id: i64,
    #[serde(rename = "title_name")]
    name: String,
    #[serde(rename = "title_poster")]
    poster: Option<String>,
}

#[derive(Deserialize)]
struct TitleDetailsResponseDto {
    title: TitleDetailsDto,
}

#[derive(Deserialize)]
struct TitleDetailsDto {
    id: i64,
    name: String,
    poster: Option<String>,
    description: Option<String>,
    series_ended: Option<bool>,
    genres: Option<Vec<DisplayNameDto>>,
    keywords: Option<Vec<DisplayNameDto>>,
    credits: Option<Vec<CreditDto>>,
    episodes: Option<Vec<EpisodeDto>>,
    episode_images: Option<Vec<EpisodeImageDto>>,
}

#[derive(Deserialize)]
struct DisplayNameDto {
    display_name: Option<String>,
}

#[derive(Deserialize)]
struct CreditDto {
    name: Option<String>,
    known_for: Option<String>,
    pivot: Option<CreditPivotDto>,
}

#[derive(Deserialize)]
struct CreditPivotDto {
    department: Option<String>,
}

#[derive(Deserialize)]
struct EpisodeDto {
    title_id: i64,
    episode_number: f32,
    name: Option<String>,
    release_date: Option<String>,
    translators: Option<Vec<TranslatorWrapperDto>>,
}

#[derive(Deserialize)]
struct TranslatorWrapperDto {
    #[serde(rename = "translatorDetails")]
    translator_details: Option<TranslatorDetailsDto>,
}

#[derive(Deserialize)]
struct TranslatorDetailsDto {
    name: Option<String>,
}

#[derive(Deserialize)]
struct EpisodeImageDto {
    #[serde(default)]
    item_order: i32,
    url: String,
}

pub struct Mangacix {
    info: SourceInfo,
    net: Net,
    now: Clock,
    iv_state: Mutex<u64>,
}

impl Mangacix {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MangaciX".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MangaciX ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            iv_state: Mutex::new(0),
        }
    }

    fn next_iv(&self) -> [u8; 12] {
        let counter = self.iv_state.lock().map_or(0, |mut guard| {
            *guard = guard.wrapping_add(1);
            *guard
        });
        let seed = (self.now)()
            .cast_unsigned()
            .wrapping_add(counter.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let first = splitmix64(seed);
        let second = splitmix64(first);
        let mut iv = [0_u8; 12];
        iv[..8].copy_from_slice(&first.to_be_bytes());
        iv[8..].copy_from_slice(&second.to_be_bytes()[..4]);
        iv
    }

    fn auth_header(&self, query: &str) -> Result<String, SourceError> {
        let cipher = Aes256Gcm::new_from_slice(AUTH_KEY)
            .map_err(|error| SourceError::Other(format!("invalid AES key: {error}")))?;
        let iv = self.next_iv();
        let plaintext = format!("{AUTH_PREFIX}{query}");
        let ciphertext = cipher
            .encrypt(Nonce::from_slice(&iv), plaintext.as_bytes())
            .map_err(|error| SourceError::Other(format!("failed to sign request: {error}")))?;
        Ok(format!(
            "{}.{}",
            STANDARD.encode(ciphertext),
            STANDARD.encode(iv)
        ))
    }

    async fn get(&self, url: &str) -> Result<Response, SourceError> {
        let parsed = Url::parse(url)
            .map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))?;
        let mut request = Request::get(url);
        if parsed.path().starts_with("/secure/") {
            request = request
                .header(
                    "X-E-H",
                    self.auth_header(parsed.query().unwrap_or_default())?,
                )
                .header("Accept", "application/json, text/plain, */*");
        }
        self.net.send(request).await
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.get(url).await?.success()?;
        parse_json(&response.text())
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn title_details(&self, url: &str) -> Result<TitleDetailsResponseDto, SourceError> {
        self.get_json(url).await
    }
}

fn splitmix64(state: u64) -> u64 {
    let mut z = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

fn parse_json<T: serde::de::DeserializeOwned>(body: &str) -> Result<T, SourceError> {
    serde_json::from_str(body).map_err(|error| SourceError::Other(format!("parse json: {error}")))
}

fn parse_instant(raw: Option<&str>) -> i64 {
    raw.and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map_or(0, |instant| instant.timestamp_millis())
}

fn number_text(number: f32) -> String {
    let text = number.to_string();
    text.strip_suffix(".0").unwrap_or(&text).to_owned()
}

fn titles_page(dto: TitlesResponseDto) -> MangasPage {
    MangasPage {
        has_next_page: dto.pagination.current_page < dto.pagination.last_page,
        mangas: dto
            .pagination
            .data
            .into_iter()
            .map(|item| SManga {
                url: item.id.to_string(),
                title: Some(item.name),
                thumbnail_url: item.poster,
                ..SManga::default()
            })
            .collect(),
    }
}

impl TitleDetailsDto {
    fn to_manga(&self) -> SManga {
        let mut genres: Vec<String> = Vec::new();
        for group in [self.genres.as_ref(), self.keywords.as_ref()]
            .into_iter()
            .flatten()
        {
            for entry in group {
                if let Some(name) = entry.display_name.as_ref()
                    && !genres.contains(name)
                {
                    genres.push(name.clone());
                }
            }
        }
        SManga {
            url: self.id.to_string(),
            title: Some(self.name.clone()),
            thumbnail_url: self.poster.clone(),
            description: self.description.clone(),
            status: match self.series_ended {
                Some(true) => STATUS_COMPLETED,
                Some(false) => STATUS_ONGOING,
                None => STATUS_UNKNOWN,
            },
            genre: if genres.is_empty() {
                None
            } else {
                Some(genres.join(", "))
            },
            author: self.author_names(),
            ..SManga::default()
        }
    }

    fn author_names(&self) -> Option<String> {
        let credits = self.credits.as_ref()?;
        let mut names: Vec<String> = Vec::new();
        for credit in credits.iter().filter(|credit| {
            is_writing(
                credit
                    .pivot
                    .as_ref()
                    .and_then(|pivot| pivot.department.as_deref()),
            ) || is_writing(credit.known_for.as_deref())
        }) {
            if let Some(name) = credit.name.as_ref().filter(|name| !name.trim().is_empty())
                && !names.contains(name)
            {
                names.push(name.clone());
            }
        }
        if names.is_empty()
            && let Some(name) = credits
                .first()
                .and_then(|credit| credit.name.as_ref())
                .filter(|name| !name.trim().is_empty())
        {
            names.push(name.clone());
        }
        if names.is_empty() {
            None
        } else {
            Some(names.join(", "))
        }
    }

    fn chapters(&self) -> Vec<SChapter> {
        let Some(episodes) = self.episodes.as_ref() else {
            return Vec::new();
        };
        let mut sorted: Vec<&EpisodeDto> = episodes.iter().collect();
        sorted.sort_by(|left, right| {
            right
                .episode_number
                .partial_cmp(&left.episode_number)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        sorted.into_iter().map(EpisodeDto::to_schapter).collect()
    }
}

fn is_writing(value: Option<&str>) -> bool {
    value.is_some_and(|value| value.eq_ignore_ascii_case("writing"))
}

impl EpisodeDto {
    fn to_schapter(&self) -> SChapter {
        let number = number_text(self.episode_number);
        let name = self
            .name
            .as_ref()
            .filter(|name| !name.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| format!("{number}. Bölüm"));
        let mut scanlators: Vec<String> = Vec::new();
        for translator in self.translators.iter().flatten() {
            if let Some(name) = translator
                .translator_details
                .as_ref()
                .and_then(|details| details.name.as_ref())
                .filter(|name| !name.trim().is_empty())
                && !scanlators.contains(name)
            {
                scanlators.push(name.clone());
            }
        }
        SChapter {
            url: format!("{}/{}", self.title_id, number_text(self.episode_number)),
            name,
            chapter_number: self.episode_number,
            scanlator: if scanlators.is_empty() {
                None
            } else {
                Some(scanlators.join(", "))
            },
            date_upload: parse_instant(self.release_date.as_deref()),
            ..SChapter::default()
        }
    }
}

fn keyword_states(changes: &[FilterChange]) -> Vec<bool> {
    let mut checked = vec![false; KEYWORDS.len()];
    for change in changes.iter().filter(|change| change.position == 1) {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(state) = inner.check_box_state
            && let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = checked.get_mut(index)
        {
            *slot = state;
        }
    }
    checked
}

fn selected_sort(changes: &[FilterChange]) -> String {
    let index = changes
        .iter()
        .rev()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0);
    SORT_VALUES
        .get(index)
        .map_or_else(|| SORT_VALUES[0].to_owned(), |value| (*value).to_owned())
}

fn search_url(page: i32, query: &str, changes: &[FilterChange]) -> Result<String, SourceError> {
    let mut url = Url::parse(&format!("{BASE_URL}/secure/titles"))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let mut pairs: Vec<(String, String)> = Vec::new();
    pairs.push(("onlyStreamable".to_owned(), "true".to_owned()));
    pairs.push(("page".to_owned(), page.to_string()));
    pairs.push(("perPage".to_owned(), PER_PAGE.to_string()));
    if !query.trim().is_empty() {
        pairs.push(("query".to_owned(), query.to_owned()));
    }
    pairs.push(("order".to_owned(), selected_sort(changes)));
    let keywords: Vec<&str> = KEYWORDS
        .iter()
        .zip(keyword_states(changes))
        .filter_map(|((_, value), checked)| checked.then_some(*value))
        .collect();
    if !keywords.is_empty() {
        pairs.push(("keyword".to_owned(), keywords.join(",")));
    }
    let mut query_pairs = url.query_pairs_mut();
    for (key, value) in pairs {
        query_pairs.append_pair(&key, &value);
    }
    drop(query_pairs);
    Ok(url.to_string())
}

fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Sıralama".to_owned(),
            values: vec![
                "Popülerlik".to_owned(),
                "Eklenme Tarihi".to_owned(),
                "Yayın Tarihi".to_owned(),
            ],
            default: 0,
        },
        Filter::Group {
            name: "Türler".to_owned(),
            filters: KEYWORDS
                .iter()
                .map(|(name, _)| Filter::CheckBox {
                    name: (*name).to_owned(),
                    default: false,
                })
                .collect(),
        },
    ]
}

#[async_trait]
impl Source for Mangacix {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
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
        let url = format!(
            "{BASE_URL}/secure/titles?onlyStreamable=true&page={page}&perPage={PER_PAGE}&order=popularity"
        );
        Ok(titles_page(self.get_json(&url).await?))
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/secure/last-episodes?page={page}");
        let dto: LastEpisodesResponseDto = self.get_json(&url).await?;
        let mut mangas: Vec<SManga> = Vec::new();
        let mut seen: Vec<i64> = Vec::new();
        for item in dto.data {
            if seen.contains(&item.id) {
                continue;
            }
            seen.push(item.id);
            mangas.push(SManga {
                url: item.id.to_string(),
                title: Some(item.name),
                thumbnail_url: item.poster,
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: dto.current_page < dto.last_page,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = search_url(page, query, filters)?;
        Ok(titles_page(self.get_json(&url).await?))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!(
            "{BASE_URL}/secure/titles/{}?titleId={}",
            manga.url, manga.url
        );
        let dto = self.title_details(&url).await?;
        let mut details = dto.title.to_manga();
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: dto.title.chapters(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/books/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_web_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let mut segments = chapter.url.split('/');
        let title_id = segments.next().unwrap_or_default();
        let Some(episode_number) = segments.next() else {
            return Ok(Vec::new());
        };
        let url = format!(
            "{BASE_URL}/secure/titles/{title_id}?titleId={title_id}&episodeNumber={episode_number}"
        );
        let dto = self.title_details(&url).await?;
        let Some(images) = dto.title.episode_images else {
            return Ok(Vec::new());
        };
        let mut sorted: Vec<&EpisodeImageDto> = images.iter().collect();
        sorted.sort_by_key(|image| image.item_order);
        Ok(sorted
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.url.clone()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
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

fn chapter_web_url(chapter: &SChapter) -> String {
    let segments: Vec<&str> = chapter.url.split('/').collect();
    if let [book, episode, ..] = segments.as_slice() {
        format!("{BASE_URL}/books/{book}/episode/{episode}")
    } else {
        format!("{BASE_URL}/books/{}", chapter.url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_details() -> TitleDetailsDto {
        TitleDetailsDto {
            id: 13519,
            name: "Osananajimi".to_owned(),
            poster: Some("https://cdn/x.jpg".to_owned()),
            description: Some("desc".to_owned()),
            series_ended: Some(false),
            genres: Some(vec![DisplayNameDto {
                display_name: Some("Romance".to_owned()),
            }]),
            keywords: Some(vec![
                DisplayNameDto {
                    display_name: Some("Romance".to_owned()),
                },
                DisplayNameDto {
                    display_name: Some("School".to_owned()),
                },
            ]),
            credits: Some(vec![
                CreditDto {
                    name: Some("Writer".to_owned()),
                    known_for: Some("writing".to_owned()),
                    pivot: None,
                },
                CreditDto {
                    name: Some("Artist".to_owned()),
                    known_for: Some("art".to_owned()),
                    pivot: None,
                },
            ]),
            episodes: None,
            episode_images: None,
        }
    }

    #[test]
    fn details_deduplicate_genres_and_pick_writers() {
        let manga = sample_details().to_manga();
        assert_eq!(manga.genre.as_deref(), Some("Romance, School"));
        assert_eq!(manga.author.as_deref(), Some("Writer"));
        assert_eq!(manga.status, 1);
    }

    #[test]
    fn authors_fall_back_to_the_first_credit() {
        let mut details = sample_details();
        details.credits = Some(vec![CreditDto {
            name: Some("Only".to_owned()),
            known_for: Some("art".to_owned()),
            pivot: None,
        }]);
        assert_eq!(details.to_manga().author.as_deref(), Some("Only"));
        details.credits = None;
        assert_eq!(details.to_manga().author, None);
    }

    #[test]
    fn chapters_sort_by_episode_and_name_themselves() {
        let mut details = sample_details();
        details.episodes = Some(vec![
            EpisodeDto {
                title_id: 13519,
                episode_number: 1.0,
                name: Some("   ".to_owned()),
                release_date: Some("2026-08-20T10:27:26.121Z".to_owned()),
                translators: Some(vec![TranslatorWrapperDto {
                    translator_details: Some(TranslatorDetailsDto {
                        name: Some("Kikka Fansub".to_owned()),
                    }),
                }]),
            },
            EpisodeDto {
                title_id: 13519,
                episode_number: 2.0,
                name: Some("Second".to_owned()),
                release_date: None,
                translators: None,
            },
        ]);
        let chapters = details.chapters();
        assert_eq!(chapters.first().unwrap().name, "Second");
        assert_eq!(chapters.get(1).unwrap().name, "1. Bölüm");
        assert_eq!(chapters.get(1).unwrap().url, "13519/1");
        assert_eq!(
            chapters.get(1).unwrap().scanlator.as_deref(),
            Some("Kikka Fansub")
        );
        assert_eq!(chapters.get(1).unwrap().date_upload, 1_787_221_646_121);
        assert_eq!(chapters.first().unwrap().chapter_number, 2.0);
    }

    #[test]
    fn search_urls_keep_the_parameter_order() {
        assert_eq!(
            search_url(1, "love", &[]).unwrap(),
            "https://mangacix.net/secure/titles?onlyStreamable=true&page=1&perPage=16&query=love&order=popularity"
        );
        let sorted = [FilterChange {
            position: 0,
            select_state: Some(1),
            ..FilterChange::default()
        }];
        assert_eq!(
            search_url(1, "", &sorted).unwrap(),
            "https://mangacix.net/secure/titles?onlyStreamable=true&page=1&perPage=16&order=created_at"
        );
    }

    #[test]
    fn keywords_are_joined_with_commas() {
        let changes = [FilterChange {
            position: 1,
            group_change: Some(Box::new(FilterChange {
                position: 1,
                check_box_state: Some(true),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        }];
        let url = search_url(1, "", &changes).unwrap();
        assert!(url.ends_with("order=popularity&keyword=magic"));
    }

    #[test]
    fn chapter_web_urls_use_the_books_path() {
        let chapter = SChapter {
            url: "13519/3".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            chapter_web_url(&chapter),
            "https://mangacix.net/books/13519/episode/3"
        );
        let bare = SChapter {
            url: "13519".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(chapter_web_url(&bare), "https://mangacix.net/books/13519");
    }

    #[test]
    fn auth_headers_are_two_base64_blocks() {
        let source = Mangacix::new("tr", Net::Tape("unused".into()), Arc::new(|| 0));
        let header = source.auth_header("page=1&perPage=16").unwrap();
        let parts: Vec<&str> = header.split('.').collect();
        assert_eq!(parts.len(), 2);
        assert_eq!(STANDARD.decode(*parts.get(1).unwrap()).unwrap().len(), 12);
        assert_ne!(header, source.auth_header("page=1&perPage=16").unwrap());
    }

    #[test]
    fn ivs_do_not_repeat() {
        let source = Mangacix::new("tr", Net::Tape("unused".into()), Arc::new(|| 0));
        let first = source.next_iv();
        let second = source.next_iv();
        assert_ne!(first, second);
    }
}
