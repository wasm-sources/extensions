mod dto;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;

use crate::dto::{
    Browse, BuildId, Chapter, ChapterImages, ChapterPage, Latest, NextData, Series, SeriesPage,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://flamecomics.xyz";
const CDN_URL: &str = "https://cdn.flamecomics.xyz/uploads/images/series";
const SOURCE_ID: i64 = 8_531_542_650_987_673_943;

pub struct FlameComics {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    build_id: Mutex<Option<String>>,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn whole_text(element: scraper::ElementRef<'_>) -> String {
    let mut out = String::new();
    for node in element.descendants() {
        match node.value() {
            scraper::Node::Text(text) => out.push_str(&text.text),
            scraper::Node::Element(element) if element.name() == "br" => out.push('\n'),
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::Element(_)
            | scraper::Node::ProcessingInstruction(_) => {}
        }
    }
    out
}

fn extract_build_id(doc: &Html) -> Result<String, SourceError> {
    let script = doc
        .select(&selector("script#__NEXT_DATA__")?)
        .next()
        .ok_or_else(|| SourceError::Other("Failed to find buildId".to_owned()))?;
    let text: String = script.text().collect();
    let data: BuildId = serde_json::from_str(&text)
        .map_err(|error| SourceError::Other(format!("Failed to find buildId: {error}")))?;
    Ok(data.build_id)
}

fn normalize_title(title: &str) -> String {
    title
        .to_lowercase()
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == ' ')
        .collect()
}

fn thumbnail_url(series: &Series, id: i32) -> String {
    format!(
        "{CDN_URL}/{id}/{}?{}#thumbnail",
        series.cover, series.last_edit
    )
}

fn to_smanga(series: &Series) -> Option<SManga> {
    let id = series.id?;
    Some(SManga {
        url: format!("/series/{id}"),
        title: Some(series.title.clone()),
        thumbnail_url: Some(thumbnail_url(series, id)),
        ..SManga::default()
    })
}

fn status_of(series: &Series) -> i32 {
    match series.status.to_lowercase().as_str() {
        "ongoing" => 1,
        "dropped" => 7,
        "hiatus" => 6,
        "completed" => 2,
        _ => 0,
    }
}

fn to_smanga_details(series: &Series) -> Result<SManga, SourceError> {
    let id = series
        .id
        .ok_or_else(|| SourceError::Other("missing series id".to_owned()))?;

    let synopsis = series
        .description
        .as_deref()
        .map_or_else(String::new, |html| {
            let fragment = Html::parse_fragment(html);
            whole_text(fragment.root_element())
        });
    let alt_names: Vec<&str> = series
        .alt_titles
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|name| name.trim())
        .filter(|name| !name.is_empty())
        .collect();
    let mut description = synopsis;
    if !alt_names.is_empty() {
        if !description.is_empty() {
            description.push_str("\n\n");
        }
        description.push_str("Alternative Names:");
        for name in alt_names {
            description.push_str("\n- ");
            description.push_str(name);
        }
    }
    let description = if description.is_empty() {
        None
    } else {
        Some(description)
    };

    let mut genres: Vec<String> = vec![series.kind.clone()];
    for tag in series.tags.as_deref().unwrap_or_default() {
        if !genres.contains(tag) {
            genres.push(tag.clone());
        }
    }

    Ok(SManga {
        url: format!("/series/{id}"),
        title: Some(series.title.clone()),
        thumbnail_url: Some(thumbnail_url(series, id)),
        description,
        genre: Some(genres.join(", ")),
        genres,
        alt_titles: series.alt_titles.clone().unwrap_or_default(),
        author: series.author.as_ref().map(|authors| authors.join(", ")),
        artist: series.artist.as_ref().map(|artists| artists.join(", ")),
        status: status_of(series),
        ..SManga::default()
    })
}

fn to_schapter(chapter: &Chapter) -> SChapter {
    let value = chapter.number.as_f64().unwrap_or_default();
    let number = format!("{value}");
    let mut name = format!("Chapter {number}");
    if let Some(title) = chapter
        .title
        .as_deref()
        .filter(|title| !title.trim().is_empty())
    {
        name.push_str(" - ");
        name.push_str(title);
    }
    SChapter {
        url: format!("/series/{}/{}", chapter.series_id, chapter.token),
        name,
        number: Some(ext_common::metadata::chapter_number_string(value)),
        chapter_number: chapter_number(value),
        scanlator: None,
        date_upload: chapter.release_date.saturating_mul(1000),
        memo: Map::new(),
        ..Default::default()
    }
}

fn chapter_number(value: f64) -> f32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "SChapter.chapter_number is f32 (ADR-010)"
    )]
    let number = value as f32;
    number
}

fn to_pages(chapter: &ChapterImages) -> Vec<Page> {
    chapter
        .images
        .values()
        .filter_map(|image| image.get("name").and_then(serde_json::Value::as_str))
        .enumerate()
        .map(|(index, name)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(format!(
                "{CDN_URL}/{}/{}/{}?{}",
                chapter.series_id, chapter.token, name, chapter.release_date
            )),
            music_key: None,
        })
        .collect()
}

impl FlameComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Flame Comics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Flame Comics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            build_id: Mutex::new(None),
        }
    }

    async fn build_id(&self) -> Result<String, SourceError> {
        if let Ok(guard) = self.build_id.lock()
            && let Some(id) = guard.as_ref()
        {
            return Ok(id.clone());
        }
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/")))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let id = extract_build_id(&doc)?;
        if let Ok(mut guard) = self.build_id.lock() {
            *guard = Some(id.clone());
        }
        Ok(id)
    }

    async fn data_url(&self, path: &str) -> Result<String, SourceError> {
        let id = self.build_id().await?;
        Ok(format!("{BASE_URL}/_next/data/{id}/{path}"))
    }

    async fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, SourceError> {
        let url = self.data_url(path).await?;
        let response = self.net.send(Request::get(url)).await?.success()?;
        let data: NextData<T> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(data.page_props)
    }

    async fn browse(&self) -> Result<Vec<Series>, SourceError> {
        let data: Browse = self.get("browse.json").await?;
        Ok(data.series)
    }

    fn manga_web_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_web_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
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
impl Source for FlameComics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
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
        let mut series = self.browse().await?;
        series.sort_by_key(|series| series.popularity_rank.unwrap_or(i32::MAX));
        Ok(MangasPage {
            mangas: series.iter().filter_map(to_smanga).collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let data: Latest = self.get("latest.json").await?;
        Ok(MangasPage {
            mangas: data.all_series.iter().filter_map(to_smanga).collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let normalized = normalize_title(query);
        let series = self.browse().await?;
        Ok(MangasPage {
            mangas: series
                .iter()
                .filter(|series| normalize_title(&series.title).contains(&normalized))
                .filter_map(to_smanga)
                .collect(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let series_id = Self::manga_web_url(&manga);
        let series_id = series_id.rsplit('/').next().unwrap_or_default();
        let page: SeriesPage = self
            .get(&format!("series/{series_id}.json?id={series_id}"))
            .await?;
        let mut details = to_smanga_details(&page.series)?;
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: page.chapters.iter().map(to_schapter).collect(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_web_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_web_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let path = Self::chapter_web_url(chapter);
        let path = path.trim_start_matches(BASE_URL).trim_start_matches('/');
        let mut segments = path.split('/');
        segments.next();
        let series_id = segments.next().unwrap_or_default();
        let token = segments.next().unwrap_or_default();
        let page: ChapterPage = self
            .get(&format!(
                "series/{series_id}/{token}.json?id={series_id}&token={token}"
            ))
            .await?;
        Ok(to_pages(&page.chapter))
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        match &page.image_url {
            Some(url) if !url.is_empty() => Ok(url.clone()),
            _ => Err(SourceError::Other("missing page image".to_owned())),
        }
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
    fn titles_are_normalized_for_search() {
        assert_eq!(
            normalize_title("Omniscient Reader's Viewpoint"),
            "omniscient readers viewpoint"
        );
        assert_eq!(normalize_title("  Love!!  "), "  love  ");
    }

    #[test]
    fn chapter_names_drop_the_trailing_zero() {
        let chapter = Chapter {
            number: crate::dto::Number::Float(315.0),
            title: Some("Giant Fable".to_owned()),
            release_date: 1_795_996_614,
            series_id: 2,
            token: "abc".to_owned(),
        };
        let converted = to_schapter(&chapter);
        assert_eq!(converted.name, "Chapter 315 - Giant Fable");
        assert_eq!(converted.url, "/series/2/abc");
        assert_eq!(converted.date_upload, 1_795_996_614_000);
    }

    #[test]
    fn details_build_the_description_and_genres() {
        let series = Series {
            title: "T".to_owned(),
            alt_titles: Some(vec![" A ".to_owned(), String::new()]),
            description: Some("<p>Hello</p>".to_owned()),
            cover: "thumbnail.png".to_owned(),
            kind: "Manhwa".to_owned(),
            tags: Some(vec!["Action".to_owned(), "Manhwa".to_owned()]),
            author: Some(vec!["A".to_owned(), "B".to_owned()]),
            artist: None,
            status: "Ongoing".to_owned(),
            id: Some(1),
            last_edit: 10,
            popularity_rank: None,
        };
        let manga = to_smanga_details(&series).unwrap();
        assert_eq!(
            manga.description.as_deref(),
            Some("Hello\n\nAlternative Names:\n- A")
        );
        assert_eq!(manga.genre.as_deref(), Some("Manhwa, Action"));
        assert_eq!(manga.author.as_deref(), Some("A, B"));
        assert_eq!(manga.artist, None);
        assert_eq!(manga.status, 1);
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://cdn.flamecomics.xyz/uploads/images/series/1/thumbnail.png?10#thumbnail")
        );
    }
}
