#[cfg(target_arch = "wasm32")]
mod wasm;

mod html;

use std::collections::HashMap;
use std::fmt::Write;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{jsoup_text, parse_selector, text_contains, unescape_entities};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://aethonwebcomics.com";
const SOURCE_ID: i64 = 5_210_693_156_893_032_326;
const PREF_SHOW_PREMIUM: &str = "show_premium_episodes";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const EPISODE_SERIES_FIELDS: &str = "meta.webcomic_series_id";
const SERIES_FIELDS: &str = "slug,title,_links,_embedded,meta.webcomic_status,meta.webcomic_series_card_image_id,\
meta.webcomic_series_description,meta.webcomic_logline,meta.webcomic_age_rating,\
meta.webcomic_update_cadence,meta.webcomic_update_day";
const SORT_ORDERS: &[(&str, &str); 3] = &[("date", "asc"), ("date", "desc"), ("title", "asc")];

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
struct Series {
    slug: String,
    title: Rendered,
    meta: SeriesMeta,
    #[serde(rename = "_embedded")]
    embedded: Embedded,
}

#[derive(Deserialize)]
struct Rendered {
    rendered: String,
}

#[derive(Deserialize)]
struct SeriesMeta {
    #[serde(rename = "webcomic_status")]
    status: String,
    #[serde(rename = "webcomic_series_card_image_id")]
    card_image_id: i64,
    #[serde(rename = "webcomic_series_description")]
    synopsis: String,
    #[serde(rename = "webcomic_logline")]
    logline: String,
    #[serde(rename = "webcomic_age_rating")]
    age_rating: String,
    #[serde(rename = "webcomic_update_cadence")]
    cadence: String,
    #[serde(rename = "webcomic_update_day")]
    day: String,
}

#[derive(Deserialize)]
struct Embedded {
    #[serde(rename = "wp:term")]
    terms: Vec<Vec<Term>>,
}

#[derive(Deserialize)]
struct Term {
    taxonomy: String,
    name: String,
}

#[derive(Deserialize)]
struct Media {
    id: i64,
    source_url: String,
}

#[derive(Clone, Deserialize)]
struct Genre {
    id: i64,
}

#[derive(Deserialize)]
struct EpisodeDate {
    id: i64,
    #[serde(rename = "date_gmt")]
    date_gmt: String,
}

#[derive(Deserialize)]
struct EpisodeSeries {
    meta: EpisodeMeta,
}

#[derive(Deserialize)]
struct EpisodeMeta {
    #[serde(rename = "webcomic_series_id")]
    series_id: i64,
}

fn query_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn build_url(base: &str, params: &[(String, String)]) -> String {
    let mut url = base.to_owned();
    for (index, (key, value)) in params.iter().enumerate() {
        url.push(if index == 0 { '?' } else { '&' });
        url.push_str(&query_encode(key));
        url.push('=');
        url.push_str(&query_encode(value));
    }
    url
}

fn title_case(input: &str) -> String {
    input
        .split('_')
        .map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .map_or_default(|first| first.to_uppercase().chain(chars).collect::<String>())
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl SeriesMeta {
    fn description(&self) -> Option<String> {
        let schedule = [self.cadence.as_str(), self.day.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .map(title_case)
            .collect::<Vec<_>>()
            .join(" on ");
        let launch = if self.status == "coming_soon" {
            "Coming Soon".to_owned()
        } else {
            String::new()
        };
        let age_rating = title_case(&self.age_rating);
        let info = [launch, age_rating, schedule]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<String>>()
            .join(" · ");
        let Ok(paragraph_selector) = parse_selector("p") else {
            return None;
        };
        let paragraphs: Vec<String> = Html::parse_fragment(&self.synopsis)
            .select(&paragraph_selector)
            .map(jsoup_text)
            .collect();
        let tagline = if paragraphs.iter().any(|text| text == &self.logline) {
            String::new()
        } else {
            self.logline.clone()
        };
        let mut parts = vec![info, tagline];
        parts.extend(paragraphs);
        let joined = parts
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<String>>()
            .join("\n\n");
        (!joined.is_empty()).then_some(joined)
    }
}

impl Embedded {
    fn terms(&self, taxonomy: &str) -> Option<String> {
        let names: Vec<&str> = self
            .terms
            .iter()
            .flatten()
            .filter(|term| term.taxonomy == taxonomy)
            .map(|term| term.name.as_str())
            .collect();
        (!names.is_empty()).then(|| names.join(", "))
    }
}

impl Series {
    fn to_smanga(&self, cover: Option<String>) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(unescape_entities(&self.title.rendered)),
            thumbnail_url: cover,
            artist: self.embedded.terms("webcomic_artist"),
            author: self.embedded.terms("webcomic_writer"),
            description: self.meta.description(),
            genre: self.embedded.terms("webcomic_genre"),
            status: match self.meta.status.as_str() {
                "ongoing" => STATUS_ONGOING,
                "hiatus" | "between_seasons" => STATUS_ON_HIATUS,
                "complete" => STATUS_COMPLETED,
                _ => STATUS_UNKNOWN,
            },
            initialized: true,
            ..SManga::default()
        }
    }
}

fn is_premium_card(card: ElementRef<'_>) -> bool {
    let Ok(selector) = parse_selector(".modfarm-webcomic-episode-card-meta") else {
        return false;
    };
    card.select(&selector)
        .any(|meta| text_contains(meta, "premium"))
}

fn episode_id(card: ElementRef<'_>) -> Option<i64> {
    card.value()
        .attr("id")?
        .strip_prefix("webcomic-episode-")?
        .parse::<i64>()
        .ok()
}

struct EpisodeCard {
    id: i64,
    url: String,
    name: String,
    chapter_number: f32,
    premium: bool,
}

fn parse_episode_cards(
    html: &str,
    response_url: &str,
    show_premium: bool,
) -> Result<Vec<EpisodeCard>, SourceError> {
    let base = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
    let document = Html::parse_document(html);
    let card_selector =
        parse_selector("[data-webcomic-episode-page] .modfarm-webcomic-episode-card")?;
    let link_selector = parse_selector("a")?;
    let name_selector = parse_selector(".modfarm-webcomic-episode-card-title")?;
    let number_selector = parse_selector(".modfarm-webcomic-episode-number")?;
    let mut cards = Vec::new();
    for card in document.select(&card_selector) {
        let premium = is_premium_card(card);
        if !show_premium && premium {
            continue;
        }
        let link = card
            .select(&link_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing episode link".to_owned()))?;
        let url = link
            .value()
            .attr("href")
            .and_then(|href| base.join(href).ok())
            .and_then(|url| {
                url.path_segments()
                    .and_then(|mut segments| segments.nth(1).map(str::to_owned))
            })
            .unwrap_or_default();
        let name = card
            .select(&name_selector)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing episode title".to_owned()))?;
        let chapter_number = card
            .select(&number_selector)
            .next()
            .map(jsoup_text)
            .and_then(|text| {
                text.trim()
                    .strip_prefix('#')
                    .unwrap_or(&text)
                    .parse::<f32>()
                    .ok()
            })
            .unwrap_or(-1.0);
        cards.push(EpisodeCard {
            id: episode_id(card).unwrap_or_default(),
            url,
            name,
            chapter_number,
            premium,
        });
    }
    Ok(cards)
}

pub struct Aethonwebcomics {
    info: SourceInfo,
    net: Net,
    show_premium: Mutex<bool>,
}

impl Aethonwebcomics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Aethon Webcomics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Aethon Webcomics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            show_premium: Mutex::new(false),
        }
    }

    fn show_premium(&self) -> bool {
        self.show_premium.lock().is_ok_and(|guard| *guard)
    }

    fn api_url(route: &str) -> String {
        format!("{BASE_URL}/wp-json/wp/v2/{route}")
    }

    fn series_url(order: Option<(&str, &str)>, extra: &[(&str, String)], page: i32) -> String {
        let mut params = vec![
            ("per_page".to_owned(), "24".to_owned()),
            ("_embed".to_owned(), "wp:term".to_owned()),
            ("_fields".to_owned(), SERIES_FIELDS.to_owned()),
        ];
        if let Some((order_by, direction)) = order {
            params.push(("orderby".to_owned(), order_by.to_owned()));
            params.push(("order".to_owned(), direction.to_owned()));
        }
        for (key, value) in extra {
            params.push(((*key).to_owned(), value.clone()));
        }
        params.push(("page".to_owned(), page.to_string()));
        build_url(&Self::api_url("webcomic_series"), &params)
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/webcomics/{}/", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/comic-episode/{}/", chapter.url)
    }

    async fn get_json<T: for<'de> Deserialize<'de>>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn fetch_covers(&self, ids: &[i64]) -> Result<HashMap<i64, String>, SourceError> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let include = ids
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let url = build_url(
            &Self::api_url("media"),
            &[
                ("include".to_owned(), include),
                ("per_page".to_owned(), "100".to_owned()),
                ("_fields".to_owned(), "id,source_url".to_owned()),
            ],
        );
        let media: Vec<Media> = self.get_json(&url).await?;
        Ok(media
            .into_iter()
            .map(|entry| (entry.id, entry.source_url))
            .collect())
    }

    async fn fetch_series(
        &self,
        order: Option<(&str, &str)>,
        extra: &[(&str, String)],
        page: i32,
    ) -> Result<MangasPage, SourceError> {
        let url = Self::series_url(order, extra, page);
        let response = self.net.send(Request::get(&url)).await?.success()?;
        let total_pages = response
            .header("x-wp-totalpages")
            .and_then(|value| value.parse::<i32>().ok())
            .unwrap_or(0);
        let series: Vec<Series> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        let ids: Vec<i64> = series
            .iter()
            .map(|entry| entry.meta.card_image_id)
            .collect();
        let covers = self.fetch_covers(&ids).await?;
        Ok(MangasPage {
            mangas: series
                .into_iter()
                .map(|entry| {
                    let cover = covers.get(&entry.meta.card_image_id).cloned();
                    entry.to_smanga(cover)
                })
                .collect(),
            has_next_page: page < total_pages,
        })
    }

    async fn fetch_genres(&self) -> Result<Vec<Genre>, SourceError> {
        let url = build_url(
            &Self::api_url("webcomic_genre"),
            &[
                ("per_page".to_owned(), "100".to_owned()),
                ("_fields".to_owned(), "id,name".to_owned()),
            ],
        );
        self.get_json(&url).await
    }

    async fn fetch_dates(&self, ids: &[i64]) -> Result<Vec<(i64, i64)>, SourceError> {
        let include = ids
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let url = build_url(
            &Self::api_url("webcomic_episode"),
            &[
                ("include".to_owned(), include),
                ("per_page".to_owned(), "100".to_owned()),
                ("_fields".to_owned(), "id,date_gmt".to_owned()),
            ],
        );
        let dates: Vec<EpisodeDate> = self.get_json(&url).await?;
        Ok(dates
            .into_iter()
            .map(|entry| (entry.id, parse_date_gmt(&entry.date_gmt)))
            .collect())
    }

    async fn latest_series_ids(&self) -> Result<Vec<i64>, SourceError> {
        let url = build_url(
            &Self::api_url("webcomic_episode"),
            &[
                ("per_page".to_owned(), "100".to_owned()),
                ("_fields".to_owned(), EPISODE_SERIES_FIELDS.to_owned()),
            ],
        );
        let episodes: Vec<EpisodeSeries> = self.get_json(&url).await?;
        let mut ids: Vec<i64> = Vec::new();
        for episode in episodes {
            if !ids.contains(&episode.meta.series_id) {
                ids.push(episode.meta.series_id);
            }
        }
        Ok(ids)
    }

    async fn get_chapters(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::manga_url(manga)))
            .await?
            .success()?;
        let cards = parse_episode_cards(&response.text(), &response.url, self.show_premium())?;
        let mut dates: HashMap<i64, i64> = HashMap::new();
        for batch in cards
            .iter()
            .map(|card| card.id)
            .collect::<Vec<i64>>()
            .chunks(100)
        {
            for (id, date) in self.fetch_dates(batch).await? {
                dates.insert(id, date);
            }
        }
        let mut chapters: Vec<SChapter> = cards
            .into_iter()
            .map(|card| SChapter {
                url: card.url,
                name: if card.premium {
                    format!("🔒 {}", card.name)
                } else {
                    card.name
                },
                chapter_number: card.chapter_number,
                date_upload: dates.get(&card.id).copied().unwrap_or_default(),
                ..SChapter::default()
            })
            .collect();
        chapters.reverse();
        Ok(chapters)
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let host = Url::parse(BASE_URL)
            .ok()
            .and_then(|base| base.host_str().map(str::to_owned));
        if host.as_deref() != url.host_str() {
            return Ok(None);
        }
        let segments: Vec<String> = url
            .path_segments()
            .map_or_default(|segments| segments.map(str::to_owned).collect());
        let Some(slug) = segments.get(1).filter(|segment| !segment.is_empty()) else {
            return Ok(None);
        };
        let (order, extra) = match segments.first().map(String::as_str) {
            Some("webcomics") => (None, vec![("slug", slug.clone())]),
            Some("comic-episode") => {
                let url = build_url(
                    &Self::api_url("webcomic_episode"),
                    &[
                        ("slug".to_owned(), slug.clone()),
                        ("_fields".to_owned(), EPISODE_SERIES_FIELDS.to_owned()),
                    ],
                );
                let episodes: Vec<EpisodeSeries> = self.get_json(&url).await?;
                let Some(episode) = episodes.first() else {
                    return Ok(None);
                };
                (None, vec![("include", episode.meta.series_id.to_string())])
            }
            _ => return Ok(None),
        };
        Ok(self
            .fetch_series(order, &extra, 1)
            .await?
            .mangas
            .into_iter()
            .next())
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.show_premium();
        vec![Preference::SwitchPreference {
            key: Some(PREF_SHOW_PREMIUM.to_owned()),
            title: Some("Show Premium episodes".to_owned()),
            summary: Some(
                "List Premium episodes, marked 🔒. They open after logging in via WebView with an account that has Premium."
                    .to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: false,
        }]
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

fn parse_date_gmt(raw: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(&format!("{raw}Z"))
        .map_or(0, |date| date.timestamp_millis())
}

fn query_is_url(query: &str) -> Option<Url> {
    Url::parse(query)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

#[async_trait]
impl Source for Aethonwebcomics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sort".to_owned(),
                values: ["Oldest", "Newest", "Title"]
                    .iter()
                    .map(|name| (*name).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(show) = value
            && let Ok(mut guard) = self.show_premium.lock()
        {
            *guard = show;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_series(Some(SORT_ORDERS[0]), &[], page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let ids = self.latest_series_ids().await?;
        let include = ids
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",");
        self.fetch_series(
            None,
            &[
                ("include", include),
                ("orderby", "include".to_owned()),
                ("order", "asc".to_owned()),
            ],
            page,
        )
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = query_is_url(query) {
            let mangas: Vec<SManga> = self.manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let mut sort = 0;
        let mut genre_state = None;
        for change in filters {
            match change.position {
                0 => genre_state = change.select_state,
                1 => {
                    if let Some(index) = change
                        .select_state
                        .and_then(|state| usize::try_from(state).ok())
                    {
                        sort = index.min(SORT_ORDERS.len() - 1);
                    }
                }
                _ => {}
            }
        }
        let mut extra = Vec::new();
        if !query.trim().is_empty() {
            extra.push(("search", query.trim().to_owned()));
        }
        if let Some(state) = genre_state
            && state > 0
        {
            let genres = self.fetch_genres().await?;
            if let Some(genre) = usize::try_from(state - 1)
                .ok()
                .and_then(|index| genres.get(index))
            {
                extra.push(("webcomic_genre", genre.id.to_string()));
            }
        }
        self.fetch_series(
            Some(
                *SORT_ORDERS
                    .get(sort)
                    .ok_or_else(|| SourceError::Other("invalid SORT_ORDERS index".to_owned()))?,
            ),
            &extra,
            page,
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
        let details = if fetch_details {
            let slug = manga.url.clone();
            self.fetch_series(None, &[("slug", slug)], 1)
                .await?
                .mangas
                .into_iter()
                .next()
                .ok_or_else(|| SourceError::Other("List is empty.".to_owned()))?
        } else {
            manga.clone()
        };
        let chapters = if fetch_chapters {
            self.get_chapters(&manga).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters,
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
        let response = self
            .net
            .send(Request::get(Self::chapter_url(chapter)))
            .await?
            .success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let document = Html::parse_document(&response.text());
        let lock_selector = parse_selector(".mf-member-lock")?;
        if document.select(&lock_selector).next().is_some() {
            return Err(SourceError::Other(
                "Premium episode: log in via WebView with an account that has Premium".to_owned(),
            ));
        }
        let image_selector = parse_selector("[data-webcomic-reader] img[data-panel-img]")?;
        Ok(document
            .select(&image_selector)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(
                    image
                        .value()
                        .attr("src")
                        .and_then(|src| base.join(src).ok())
                        .map_or_default(Into::into),
                ),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_query_values_strictly() {
        assert_eq!(query_encode("wp:term"), "wp%3Aterm");
        assert_eq!(query_encode("a,b"), "a%2Cb");
        assert_eq!(query_encode("a b"), "a%20b");
        assert_eq!(query_encode("love"), "love");
    }

    #[test]
    fn builds_the_series_url_in_request_order() {
        let url =
            Aethonwebcomics::series_url(Some(("date", "asc")), &[("search", "love".to_owned())], 2);
        assert_eq!(
            url,
            format!(
                "https://aethonwebcomics.com/wp-json/wp/v2/webcomic_series?per_page=24&_embed=wp%3Aterm&_fields={}&orderby=date&order=asc&search=love&page=2",
                query_encode(SERIES_FIELDS)
            )
        );
    }

    #[test]
    fn title_cases_underscored_words() {
        assert_eq!(title_case("weekly"), "Weekly");
        assert_eq!(title_case("between_seasons"), "Between Seasons");
    }

    #[test]
    fn parses_episode_dates() {
        assert_eq!(parse_date_gmt("2026-11-17T22:37:14"), 1_794_955_034_000);
        assert_eq!(parse_date_gmt("not a date"), 0);
    }
}
