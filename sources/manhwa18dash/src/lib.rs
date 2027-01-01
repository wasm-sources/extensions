#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod filters;
mod html;
mod markdown;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::NaiveDateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde::de::DeserializeOwned;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{SeriesDataDto, SeriesDto, SeriesListDto};
use crate::filters::{
    GENRE_HINT, genre_filter, genre_key, sort_filter, sort_value, status_filter, status_value,
};
use crate::html::{
    abs_url, collapse_ascii_whitespace, doc_base_url, jsoup_text, own_text, parse_selector,
};
use crate::markdown::MarkdownBuilder;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manhwa18dash.com";
const CDN_URL: &str = "https://cdn.manhwa18dash.com";
const SOURCE_ID: i64 = 964_627_071_039_073_400;
const SOURCE_NAME: &str = "Manhwa18Dash";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const DATE_FORMAT: &str = "%Y-%m-%d %H:%M:%S";
const UNKNOWN_AUTHOR: &str = "Unknown Author";

pub struct Manhwa18Dash {
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<String>>>,
}

impl Manhwa18Dash {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            genres: Mutex::new(None),
        }
    }

    fn cached_genres(&self) -> Option<Vec<String>> {
        self.genres.lock().ok().and_then(|genres| genres.clone())
    }

    fn store_genres(&self, genres: Vec<String>) {
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres);
        }
    }

    fn selected_genres(&self, changes: &[FilterChange]) -> Vec<String> {
        let Some(genres) = self.cached_genres() else {
            return Vec::new();
        };
        let mut keys = Vec::new();
        for change in changes {
            if usize::try_from(change.position) != Ok(filters::GENRE_GROUP) {
                continue;
            }
            let Some(inner) = change.group_change.as_deref() else {
                continue;
            };
            if inner.check_box_state != Some(true) {
                continue;
            }
            let Ok(position) = usize::try_from(inner.position) else {
                continue;
            };
            if let Some(name) = genres.get(position) {
                let key = genre_key(name);
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }
        keys
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base))
    }

    async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Request::get(url).header("Referer", format!("{BASE_URL}/manhwa")))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_series(&self) -> Result<Vec<SeriesDto>, SourceError> {
        let list: SeriesListDto = self.get_json(&format!("{BASE_URL}/data.json")).await?;
        Ok(list.series)
    }

    async fn fetch_series_data(&self) -> Result<HashMap<String, SeriesDataDto>, SourceError> {
        self.get_json(&format!("{BASE_URL}/upload.php?fetch=all_data"))
            .await
    }

    async fn series_page(
        &self,
        query: &str,
        sort: &str,
        status: Option<&str>,
        genres: &[String],
    ) -> Result<MangasPage, SourceError> {
        let term = query.trim().to_lowercase();
        let mut series: Vec<SeriesDto> = self
            .fetch_series()
            .await?
            .into_iter()
            .filter(|item| item.matches(&term, status, genres))
            .collect();
        if sort != "newest" {
            let data = self.fetch_series_data().await?;
            if sort == "popular" {
                series.sort_by_cached_key(|item| {
                    std::cmp::Reverse(data.get(&item.slug).map_or(0, SeriesDataDto::views))
                });
            } else {
                series.sort_by(|left, right| {
                    let new = data.get(&right.slug);
                    let old = data.get(&left.slug);
                    new.map_or("", SeriesDataDto::last_update)
                        .cmp(old.map_or("", SeriesDataDto::last_update))
                        .then_with(|| {
                            new.map_or(0, SeriesDataDto::chapter_count)
                                .cmp(&old.map_or(0, SeriesDataDto::chapter_count))
                        })
                });
            }
        }
        let cdn = Url::parse(CDN_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: series
                .iter()
                .map(|item| SManga {
                    url: item.url(),
                    title: Some(item.title.clone()),
                    thumbnail_url: item.thumbnail(&cdn),
                    ..SManga::default()
                })
                .collect(),
            has_next_page: false,
        })
    }

    fn parse_details(document: &Html, base: &Url, manga_url: &str) -> Result<SManga, SourceError> {
        let title_selector = parse_selector("#mangaTitle")?;
        let title = document
            .select(&title_selector)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let cover_selector = parse_selector("#mangaCoverImg")?;
        let author_selector = parse_selector("#mangaAuthor")?;
        let genres_selector = parse_selector("#mangaGenres a.tag")?;
        let tags_selector = parse_selector("#mangaGenres span.tag")?;
        let votes_selector = parse_selector("#ratingVotes")?;
        let rating_selector = parse_selector("#ratingScoreBadge")?;
        let synopsis_selector = parse_selector("#mangaSynopsis")?;
        let alt_selector = parse_selector("#altTitlesText")?;

        let author = document
            .select(&author_selector)
            .next()
            .and_then(|element| {
                let text = jsoup_text(element);
                (!text.is_empty() && text != UNKNOWN_AUTHOR).then_some(text)
            });
        let genre_names: Vec<String> = document.select(&genres_selector).map(jsoup_text).collect();
        let genre = (!genre_names.is_empty()).then(|| genre_names.join(", "));
        let tags: Vec<String> = document
            .select(&tags_selector)
            .map(|element| collapse_ascii_whitespace(&jsoup_text(element)).to_lowercase())
            .collect();
        let status = if tags.iter().any(|tag| tag == "ongoing") {
            1
        } else if tags.iter().any(|tag| tag == "completed") {
            2
        } else {
            0
        };
        let votes = document
            .select(&votes_selector)
            .next()
            .map(jsoup_text)
            .and_then(|text| text.parse::<i32>().ok())
            .unwrap_or(0);
        let rating = document
            .select(&rating_selector)
            .next()
            .map(jsoup_text)
            .and_then(|text| text.parse::<f64>().ok())
            .filter(|_| votes > 0);
        let year = tags
            .iter()
            .find(|tag| tag.len() == 4 && tag.chars().all(|ch| ch.is_ascii_digit()));

        let mut description = MarkdownBuilder::new();
        description.rating(rating, 5, Some(votes));
        description.info(year.map(String::as_str));
        description.description_html(document.select(&synopsis_selector).next(), base);
        let alt_titles = alt_titles(document, &alt_selector, &title)?;
        description.alt_titles(&alt_titles, "Alternative Names");

        Ok(SManga {
            url: manga_url.to_owned(),
            title: Some(title),
            author,
            thumbnail_url: document
                .select(&cover_selector)
                .next()
                .map(|element| abs_url(base, element, "src")),
            alt_titles,
            rating: rating
                .and_then(|score| ext_common::metadata::rating_from_scale(score, 5.0, Some(votes))),
            description: description.build(),
            genres: genre_names,
            genre,
            status,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..SManga::default()
        })
    }

    fn parse_chapters(document: &Html, manga_url: &str) -> Result<Vec<SChapter>, SourceError> {
        let cards_selector = parse_selector("#chapter-list a.chapter-card")?;
        let number_selector = parse_selector(".ch-num")?;
        let mut chapters = Vec::new();
        for card in document.select(&cards_selector) {
            let Some(folder) = card.attr("data-ch") else {
                return Err(SourceError::Other("missing chapter id".to_owned()));
            };
            let Some(name) = card.select(&number_selector).next().map(jsoup_text) else {
                return Err(SourceError::Other("missing chapter name".to_owned()));
            };
            let date_upload = card
                .attr("data-added")
                .and_then(|raw| NaiveDateTime::parse_from_str(raw.trim(), DATE_FORMAT).ok())
                .map_or(0, |date| date.and_utc().timestamp_millis());
            chapters.push(SChapter {
                url: format!("{manga_url}/chapter-{folder}"),
                name,
                chapter_number: -1.0,
                date_upload,
                scanlator: None,
                memo: Map::new(),
                ..Default::default()
            });
        }
        Ok(chapters)
    }

    fn shape_filters(genres: &[String]) -> Vec<Filter> {
        vec![
            sort_filter(),
            status_filter(),
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: GENRE_HINT.to_owned(),
            },
            genre_filter(genres),
        ]
    }
}

fn alt_titles(
    document: &Html,
    selector: &scraper::Selector,
    title: &str,
) -> Result<Vec<String>, SourceError> {
    let Some(element) = document.select(selector).next() else {
        return Ok(Vec::new());
    };
    let hidden_selector = parse_selector("#altTitlesHidden")?;
    let hidden = document
        .select(&hidden_selector)
        .next()
        .map_or_else(String::new, jsoup_text);
    let raw = format!("{} • {}", own_text(element), hidden);
    let mut titles: Vec<String> = Vec::new();
    for part in raw.split('•') {
        let part = part.trim();
        if part.is_empty() || part == title || titles.iter().any(|seen| seen == part) {
            continue;
        }
        titles.push(part.to_owned());
    }
    Ok(titles)
}

fn chapter_folder(chapter: &SChapter) -> &str {
    chapter
        .url
        .rsplit("/chapter-")
        .next()
        .unwrap_or(&chapter.url)
}

fn image_matches_folder(image: &str, folder: &str) -> bool {
    Url::parse(image)
        .ok()
        .and_then(|url| {
            url.path_segments()
                .and_then(|mut segments| segments.nth(2).map(str::to_owned))
        })
        .is_some_and(|segment| segment == folder)
}

fn page_images(document: &Html, base: &Url) -> Result<Vec<String>, SourceError> {
    let selector = parse_selector("#pages-container img.manga-page")?;
    Ok(document
        .select(&selector)
        .map(|image| {
            let lazy = abs_url(base, image, "data-src");
            if lazy.is_empty() {
                abs_url(base, image, "src")
            } else {
                lazy
            }
        })
        .collect())
}

#[async_trait]
impl Source for Manhwa18Dash {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(Self::shape_filters(&genres));
        }
        let _preload = self.cached_filter_data().await;
        Ok(vec![
            sort_filter(),
            status_filter(),
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.series_page("", "popular", None, &[]).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.series_page("", "latest", None, &[]).await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let genres = self.selected_genres(changes);
        let status = status_value(changes);
        let sort = sort_value(changes);
        self.series_page(query, sort, status, &genres).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        Ok(MangaUpdate {
            manga: Self::parse_details(&document, &base, &manga.url)?,
            chapters: Self::parse_chapters(&document, &manga.url)?,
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
        let (document, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        let folder = chapter_folder(chapter);
        let images = page_images(&document, &base)?;
        if !images
            .first()
            .is_some_and(|image| image_matches_folder(image, folder))
        {
            return Ok(Vec::new());
        }
        Ok(images
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.clone()),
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
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))?;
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

impl Manhwa18Dash {
    async fn cached_filter_data(&self) -> Result<Vec<String>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(genres);
        }
        let fetched: Vec<String> = self
            .fetch_series()
            .await?
            .into_iter()
            .flat_map(|series| series.genres)
            .map(|genre| genre.trim().to_owned())
            .collect();
        let mut genres: Vec<String> = Vec::new();
        for genre in fetched {
            let key = genre_key(&genre);
            if genres.iter().any(|kept| genre_key(kept) == key) {
                continue;
            }
            genres.push(genre);
        }
        genres.sort_by_key(|genre| genre.to_lowercase());
        self.store_genres(genres.clone());
        Ok(genres)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_chapter_urls_and_folders() {
        let chapter = SChapter {
            url: "/manga/the-professors-secret-account/chapter-Bolum_58".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(chapter_folder(&chapter), "Bolum_58");
        assert!(image_matches_folder(
            "https://cdn.manhwa18dash.com/mangas/x/Bolum_58/01.webp",
            "Bolum_58"
        ));
        assert!(!image_matches_folder(
            "https://cdn.manhwa18dash.com/mangas/x/Bolum_43/01.webp",
            "Bolum_58"
        ));
    }

    #[test]
    fn parses_listing_dates() {
        assert_eq!(
            NaiveDateTime::parse_from_str("2026-11-28 20:01:45", DATE_FORMAT)
                .map(|date| date.and_utc().timestamp_millis())
                .unwrap(),
            1_795_896_105_000
        );
    }
}
