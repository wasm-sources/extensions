mod dto;
mod nextjs;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{Html, Selector};
use serde_json::Map;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;
use url::form_urlencoded;

use crate::dto::{Chapter, PageOverlay, ReaderChapter, Series, SeriesCard};
use crate::nextjs::extract_nextjs_html;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangamachina.com";
const NAME: &str = "MangaMachina";
const DOMAINS: &[&str] = &["mangamachina.com", "rawkuma.me"];

const ORDERS: &[&str] = &["popular", "date", "title", "rating"];
const STATUSES: &[&str] = &["", "ongoing", "completed", "hiatus", "cancelled"];
const TYPES: &[&str] = &["", "manga", "manhwa", "manhua", "novel"];
const GENRES: &[&str] = &[
    "Action",
    "Adult",
    "Adventure",
    "Comedy",
    "Crime",
    "Drama",
    "Ecchi",
    "Fantasy",
    "Gender Bender",
    "Girls' Love",
    "Harem",
    "Hentai",
    "Historical",
    "Horror",
    "isekai",
    "Josei",
    "Lolicon",
    "magic",
    "Martial Arts",
    "Mature",
    "Mecha",
    "Mystery",
    "Oneshot",
    "Psychological",
    "Romance",
    "School Life",
    "Sci-fi",
    "Seinen",
    "Shotacon",
    "Shoujo",
    "Shoujo Ai",
    "Shounen",
    "Shounen Ai",
    "Slice of Life",
    "Smut",
    "Sports",
    "Supernatural",
    "Thriller",
    "Tragedy",
    "Yaoi",
    "Yuri",
];

const ORDER_FILTER: i32 = 0;
const STATUS_FILTER: i32 = 1;
const TYPE_FILTER: i32 = 2;
const GENRE_FILTER: i32 = 3;

pub struct RawkumaMe {
    info: SourceInfo,
    lang: String,
    site: String,
    net: Net,
}

impl RawkumaMe {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = if lang == "es" {
            3_962_273_475_579_482_161
        } else {
            5_509_878_196_968_851_775
        };
        let site = if lang == "es" {
            format!("{BASE_URL}/es")
        } else {
            BASE_URL.to_owned()
        };
        Self {
            info: SourceInfo {
                id,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            lang: lang.to_owned(),
            site,
            net,
        }
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}/manga/{}", self.site, manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}/manga/{}", self.site, chapter.url)
    }

    async fn browse(
        &self,
        page: i32,
        order: &str,
        params: &[(&str, &str)],
    ) -> Result<MangasPage, SourceError> {
        let mut url = format!(
            "{BASE_URL}/manga?lang={}&order={order}&page={page}",
            self.lang
        );
        for (name, value) in params {
            url.push('&');
            url.push_str(name);
            url.push('=');
            url.push_str(&encode(value));
        }
        let response = self.net.send(Request::get(url)).await?.success()?;
        let body = response.text();
        let cards = extract_series_cards(&body)?.unwrap_or_default();
        let doc = Html::parse_document(&body);
        let has_next_page = doc.select(&selector("a[rel=next]")?).next().is_some();
        Ok(MangasPage {
            mangas: cards.iter().map(card_to_manga).collect(),
            has_next_page,
        })
    }

    async fn series(&self, manga: &SManga) -> Result<Series, SourceError> {
        let url = format!(
            "{BASE_URL}/api/series?lang={}&slugs={}",
            self.lang,
            encode(&manga.url)
        );
        let response = self.net.send(Request::get(url)).await?.success()?;
        let series: Vec<Series> = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid series: {error}")))?;
        series
            .into_iter()
            .next()
            .ok_or_else(|| SourceError::Other("List is empty.".to_owned()))
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let Some(host) = url.host_str() else {
            return Ok(None);
        };
        if !DOMAINS.contains(&host) {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        let Some(index) = segments.iter().position(|segment| *segment == "manga") else {
            return Ok(None);
        };
        let Some(slug) = segments.get(index + 1).filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: (*slug).to_owned(),
            ..SManga::default()
        };
        Ok(Some(self.details(&manga).await?))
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

#[async_trait]
impl Source for RawkumaMe {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Order".to_owned(),
                values: vec![
                    "Popular".to_owned(),
                    "Latest update".to_owned(),
                    "Title A-Z".to_owned(),
                    "Rating".to_owned(),
                ],
                default: 0,
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: vec![
                    "All".to_owned(),
                    "Ongoing".to_owned(),
                    "Completed".to_owned(),
                    "Hiatus".to_owned(),
                    "Cancelled".to_owned(),
                ],
                default: 0,
            },
            Filter::Select {
                name: "Type".to_owned(),
                values: vec![
                    "All".to_owned(),
                    "Manga".to_owned(),
                    "Manhwa".to_owned(),
                    "Manhua".to_owned(),
                    "Novel".to_owned(),
                ],
                default: 0,
            },
            Filter::Group {
                name: "Genres".to_owned(),
                filters: GENRES
                    .iter()
                    .map(|genre| Filter::CheckBox {
                        name: (*genre).to_owned(),
                        default: false,
                    })
                    .collect(),
            },
        ])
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
        self.browse(page, "popular", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, "date", &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return Ok(MangasPage {
                mangas: self.manga_by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        let order = selected(filters, ORDER_FILTER, ORDERS).unwrap_or("popular");
        let genres = checked_genres(filters);
        let mut params: Vec<(&str, &str)> = Vec::new();
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            params.push(("q", trimmed));
        }
        if let Some(status) = selected(filters, STATUS_FILTER, STATUSES) {
            params.push(("status", status));
        }
        if let Some(kind) = selected(filters, TYPE_FILTER, TYPES) {
            params.push(("type", kind));
        }
        if let Some(genres) = genres.as_deref() {
            params.push(("genre", genres));
        }
        self.browse(page, order, &params).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let series = self.series(&manga).await?;
        Ok(MangaUpdate {
            manga: series_details(&series),
            chapters: series_chapters(&series, &self.lang),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| self.manga_url(manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(self.chapter_url(chapter)))
            .await?
            .success()?;
        let Some(reader) = reader_chapter(&response.text())? else {
            return Ok(Vec::new());
        };
        let reader: ReaderChapter = serde_json::from_value(reader)
            .map_err(|error| SourceError::Other(format!("invalid reader chapter: {error}")))?;
        let mut pages = Vec::with_capacity(reader.pages.len());
        for (index, page) in reader.pages.iter().enumerate() {
            let svg = page
                .text
                .get(&self.lang)
                .filter(|svg| !svg.trim().is_empty());
            let image_url = match svg {
                None => page.url.clone(),
                Some(svg) => {
                    let overlay = PageOverlay {
                        width: page.width,
                        height: page.height,
                        svg: svg.clone(),
                    };
                    let json = serde_json::to_string(&overlay)
                        .map_err(|error| SourceError::Other(error.to_string()))?;
                    format!("{}#{json}", page.url)
                }
            };
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            });
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let url = url.split_once('#').map_or(url.as_str(), |(plain, _)| plain);
        let fetched = self.fetch_to_file(url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

impl RawkumaMe {
    async fn details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let series = self.series(manga).await?;
        Ok(series_details(&series))
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn encode(value: &str) -> String {
    form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

fn extract_series_cards(body: &str) -> Result<Option<Vec<SeriesCard>>, SourceError> {
    let Some(found) = extract_nextjs_html(body, &series_card_predicate)? else {
        return Ok(None);
    };
    let cards: Vec<SeriesCard> = serde_json::from_value(found)
        .map_err(|error| SourceError::Other(format!("invalid series cards: {error}")))?;
    Ok(Some(cards))
}

fn reader_chapter(body: &str) -> Result<Option<Value>, SourceError> {
    extract_nextjs_html(body, &reader_predicate)
}

fn series_card_predicate(value: &Value) -> bool {
    value.as_array().is_some_and(|items| {
        items
            .first()
            .and_then(Value::as_object)
            .is_some_and(|first| first.contains_key("slug") && first.contains_key("title"))
    })
}

fn reader_predicate(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|object| object.contains_key("pages") && object.contains_key("fonts"))
}

fn selected<'a>(
    filters: &[FilterChange],
    position: i32,
    options: &'a [&'a str],
) -> Option<&'a str> {
    let state = filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or_default();
    options
        .get(state)
        .copied()
        .filter(|value| !value.is_empty())
}

fn checked_genres(filters: &[FilterChange]) -> Option<String> {
    let mut state = vec![false; GENRES.len()];
    for change in filters
        .iter()
        .filter(|change| change.position == GENRE_FILTER)
    {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        let Some(checked) = inner.check_box_state else {
            continue;
        };
        if let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = state.get_mut(index)
        {
            *slot = checked;
        }
    }
    let genres: Vec<&str> = GENRES
        .iter()
        .copied()
        .zip(state)
        .filter_map(|(genre, checked)| checked.then_some(genre))
        .collect();
    (!genres.is_empty()).then(|| genres.join(","))
}

fn card_to_manga(card: &SeriesCard) -> SManga {
    SManga {
        url: card.slug.clone(),
        title: Some(card.title.clone()),
        thumbnail_url: card
            .cover
            .as_ref()
            .map(|cover| format!("{BASE_URL}{cover}")),
        ..SManga::default()
    }
}

fn series_details(series: &Series) -> SManga {
    let mut genres = series.genres.clone();
    if let Some(kind) = &series.kind {
        let mut characters = kind.chars();
        let kind = characters.next().map_or_else(String::new, |first| {
            first.to_uppercase().collect::<String>() + characters.as_str()
        });
        genres.push(kind);
    }
    let mut description = String::new();
    if let Some(synopsis) = &series.synopsis {
        description.push_str(synopsis);
    }
    if !series.alt_titles.is_empty() {
        if !description.is_empty() {
            description.push_str("\n\n");
        }
        description.push_str("Alternative titles:\n");
        description.push_str(
            &series
                .alt_titles
                .iter()
                .map(|title| format!("• {title}"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }
    SManga {
        url: series.slug.clone(),
        title: Some(series.title.clone()),
        artist: series.artist.clone(),
        author: series.author.clone(),
        original_language: series
            .kind
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned),
        alt_titles: series.alt_titles.clone(),
        description: Some(description),
        genre: Some(genres.join(", ")),
        status: status_of(series.status.as_deref()),
        thumbnail_url: series
            .cover
            .as_ref()
            .map(|cover| format!("{BASE_URL}{cover}")),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    }
}

fn status_of(status: Option<&str>) -> i32 {
    match status {
        Some("ongoing") => 1,
        Some("completed") => 2,
        Some("hiatus") => 6,
        Some("cancelled") => 5,
        _ => 0,
    }
}

fn chapter_number_text(number: f32) -> String {
    let text = number.to_string();
    text.strip_suffix(".0")
        .map_or_else(|| text.clone(), str::to_owned)
}

fn chapter_date(chapter: &Chapter) -> i64 {
    chapter
        .translated_at
        .as_deref()
        .or(chapter.released_at.as_deref())
        .map_or(0, |date| {
            chrono::DateTime::parse_from_rfc3339(date).map_or(0, |parsed| parsed.timestamp_millis())
        })
}

fn series_chapters(series: &Series, lang: &str) -> Vec<SChapter> {
    series
        .chapters
        .iter()
        .filter(|chapter| chapter.langs.iter().any(|code| code == lang))
        .map(|chapter| SChapter {
            url: format!("{}/{}", series.slug, chapter.slug),
            name: format!("Chapter {}", chapter_number_text(chapter.number)),
            number: Some(chapter.number.to_string()),
            chapter_number: chapter.number,
            scanlator: None,
            date_upload: chapter_date(chapter),
            memo: Map::new(),
            ..Default::default()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_names_drop_a_whole_number_suffix() {
        assert_eq!(chapter_number_text(39.3), "39.3");
        assert_eq!(chapter_number_text(39.0), "39");
    }

    #[test]
    fn statuses_map_to_smanga_values() {
        assert_eq!(status_of(Some("ongoing")), 1);
        assert_eq!(status_of(Some("completed")), 2);
        assert_eq!(status_of(Some("hiatus")), 6);
        assert_eq!(status_of(Some("cancelled")), 5);
        assert_eq!(status_of(None), 0);
    }

    #[test]
    fn cards_are_built_from_the_site_domains() {
        let en = RawkumaMe::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(en.info().id, 5_509_878_196_968_851_775);
        assert_eq!(en.info().display_name, "MangaMachina (EN)");
        assert_eq!(
            en.manga_url(&SManga {
                url: "abc".to_owned(),
                ..SManga::default()
            }),
            "https://mangamachina.com/manga/abc"
        );
        let es = RawkumaMe::new("es", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(
            es.manga_url(&SManga {
                url: "abc".to_owned(),
                ..SManga::default()
            }),
            "https://mangamachina.com/es/manga/abc"
        );
    }

    #[test]
    fn genres_follow_the_checked_children() {
        let change = FilterChange {
            position: GENRE_FILTER,
            group_change: Some(Box::new(FilterChange {
                position: 18,
                check_box_state: Some(true),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        assert_eq!(checked_genres(&[change]).as_deref(), Some("Martial Arts"));
        assert_eq!(checked_genres(&[]), None);
    }
}
