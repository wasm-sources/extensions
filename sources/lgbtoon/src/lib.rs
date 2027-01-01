#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod filters;
mod markdown;
mod nextjs;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, TriState,
};
use ext_common::{Net, Request};
use scraper::{Html, Selector};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterDto, ReaderDto, TitleDto, TitleItemDto, TitlesDto};
use crate::filters::{
    SUBGENRES, build_filters, selected_sort, selected_subgenre, selected_tags, selected_types,
};
use crate::markdown::MarkdownBuilder;
use crate::nextjs::extract_next_js;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://lgbtoon.com";
const SOURCE_ID: i64 = 7_348_724_258_803_698_620;
const SUBGENRE_PREF: &str = "subgenre";
const PREF_SUMMARY: &str =
    "%s\nShown in Popular and Latest, and the default of the Subgenre filter";
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const CANCELLED: i32 = 5;
const ON_HIATUS: i32 = 6;

pub struct Lgbtoon {
    info: SourceInfo,
    net: Net,
    subgenre: Mutex<String>,
}

fn status_code(status: Option<&str>) -> i32 {
    match status {
        Some("releasing") => ONGOING,
        Some("finished") => COMPLETED,
        Some("on_hiatus") => ON_HIATUS,
        Some("discontinued") => CANCELLED,
        _ => 0,
    }
}

fn join_names(names: &[crate::dto::NameDto]) -> Option<String> {
    let joined = names
        .iter()
        .map(|name| name.title.clone())
        .collect::<Vec<_>>()
        .join(", ");
    Some(joined).filter(|joined| !joined.is_empty())
}

fn genre_text(title: &TitleDto) -> Option<String> {
    let mut genres: Vec<String> = title.type_label.iter().cloned().collect();
    for genre in &title.genres {
        if !genres.contains(&genre.title) {
            genres.push(genre.title.clone());
        }
    }
    Some(genres.join(", ")).filter(|genres| !genres.is_empty())
}

fn chapter_number_text(number: f64) -> String {
    let text = format!("{number}");
    text.strip_suffix(".0")
        .map_or_else(|| text.clone(), str::to_owned)
}

fn chapter_timestamp(id: &str) -> i64 {
    let prefix: String = id.chars().take(8).collect();
    i64::from_str_radix(&prefix, 16).map_or(0, |seconds| seconds.saturating_mul(1000))
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "SChapter.chapter_number is f32"
)]
fn chapter_number(number: f64) -> f32 {
    number as f32
}

fn chapter_name(chapter: &ChapterDto) -> String {
    let subtitle = chapter
        .name
        .as_deref()
        .map_or("", |name| name.split_once(':').map_or("", |(_, rest)| rest))
        .trim();
    let number = chapter_number_text(chapter.number);
    if subtitle.is_empty() {
        format!("Chapter {number}")
    } else {
        format!("Chapter {number}: {subtitle}")
    }
}

fn to_smanga(title: &TitleDto) -> SManga {
    let mut markdown = MarkdownBuilder::new();
    let Ok(base) = Url::parse(BASE_URL) else {
        return SManga::default();
    };
    if let Some(synopsis) = &title.synopsis_html {
        let doc = Html::parse_document(&format!("<html><body>{synopsis}</body></html>"));
        let body = Selector::parse("body")
            .ok()
            .and_then(|body| doc.select(&body).next());
        markdown.description_html(body, &base, true);
    }
    markdown.alt_titles(title.alt_titles.clone(), "Alternative Names");
    SManga {
        url: title.url.clone(),
        title: Some(title.title.clone()),
        thumbnail_url: title.poster.clone(),
        author: join_names(&title.authors),
        artist: join_names(&title.artists),
        alt_titles: title.alt_titles.clone(),
        genres: genre_text(title)
            .map_or_else(Vec::new, |s| s.split(", ").map(str::to_owned).collect()),
        genre: genre_text(title),
        description: markdown.build(),
        status: status_code(title.status.as_deref()),
        ..SManga::default()
    }
}

fn to_schapter(chapter: &ChapterDto, manga_url: &str) -> SChapter {
    SChapter {
        url: format!("{manga_url}/chapter/{}", chapter.id),
        name: chapter_name(chapter),
        number: Some(ext_common::metadata::chapter_number_string(chapter.number)),
        scanlators: chapter.source.iter().cloned().collect(),
        chapter_number: chapter_number(chapter.number),
        scanlator: chapter.source.clone(),
        date_upload: chapter_timestamp(&chapter.id),
        ..SChapter::default()
    }
}

impl Lgbtoon {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "LGBToon".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("LGBToon ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            subgenre: Mutex::new(String::new()),
        }
    }

    fn subgenre_preference(&self) -> String {
        self.subgenre
            .lock()
            .map_or_else(|_| String::new(), |guard| guard.clone())
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::ListPreference {
            key: Some(SUBGENRE_PREF.to_owned()),
            title: Some("Subgenre".to_owned()),
            summary: Some(PREF_SUMMARY.to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.subgenre_preference()),
            default: Some(String::new()),
            entries: SUBGENRES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            entry_values: SUBGENRES
                .iter()
                .map(|(_, value)| value.unwrap_or_default().to_owned())
                .collect(),
        }]
    }

    fn titles_url(page: i32, sort: &str) -> Result<Url, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/api/titles"))
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        url.query_pairs_mut()
            .append_pair("sort", sort)
            .append_pair("page", &page.to_string())
            .append_pair("limit", "24");
        Ok(url)
    }

    fn add_subgenre(url: &mut Url, subgenre: Option<&str>) {
        if let Some(subgenre) = subgenre {
            url.query_pairs_mut().append_pair("demographics", subgenre);
        }
    }

    fn add_list(url: &mut Url, name: &str, values: &[&str]) {
        if !values.is_empty() {
            url.query_pairs_mut().append_pair(name, &values.join(","));
        }
    }

    async fn get_json<T: DeserializeOwned>(&self, url: &Url) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Request::get(url.as_str()).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid json response: {error}")))
    }

    async fn get_html(&self, url: &str) -> Result<String, SourceError> {
        Ok(self.net.send(Request::get(url)).await?.success()?.text())
    }

    async fn titles(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let data: TitlesDto = self.get_json(url).await?;
        Ok(MangasPage {
            mangas: data.data.items.iter().map(item_to_manga).collect(),
            has_next_page: data.data.page < data.data.total_pages,
        })
    }

    async fn title_details(&self, url: &str) -> Result<TitleDto, SourceError> {
        let html = self.get_html(url).await?;
        extract_next_js(&html, &["url", "title", "chapters"])
            .and_then(|value| serde_json::from_value(value).ok())
            .ok_or_else(|| SourceError::Other("missing title details".to_owned()))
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

fn item_to_manga(item: &TitleItemDto) -> SManga {
    SManga {
        url: item.href.clone(),
        title: Some(item.title.clone()),
        thumbnail_url: item.cover.clone(),
        ..SManga::default()
    }
}

#[async_trait]
impl Source for Lgbtoon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters(&self.subgenre_preference()))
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
            && let PrefValue::Text(value) = value
            && let Ok(mut guard) = self.subgenre.lock()
        {
            *guard = value;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let preference = self.subgenre_preference();
        let mut url = Self::titles_url(page, "views_7d:desc")?;
        Self::add_subgenre(
            &mut url,
            Some(preference.as_str()).filter(|value| !value.is_empty()),
        );
        self.titles(&url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let preference = self.subgenre_preference();
        let mut url = Self::titles_url(page, filters::LATEST)?;
        Self::add_subgenre(
            &mut url,
            Some(preference.as_str()).filter(|value| !value.is_empty()),
        );
        self.titles(&url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let preference = self.subgenre_preference();
        let mut url = Self::titles_url(page, selected_sort(changes))?;
        if !query.trim().is_empty() {
            url.query_pairs_mut().append_pair("keyword", query.trim());
        }
        Self::add_subgenre(&mut url, selected_subgenre(changes, &preference));
        Self::add_list(&mut url, "type", &selected_types(changes));
        Self::add_list(&mut url, "tag", &selected_tags(changes, TriState::Include));
        Self::add_list(
            &mut url,
            "genres_ex",
            &selected_tags(changes, TriState::Exclude),
        );
        self.titles(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let title = self
            .title_details(&format!("{BASE_URL}{}", manga.url))
            .await?;
        let chapters = title
            .chapters
            .iter()
            .map(|chapter| to_schapter(chapter, &title.url))
            .collect();
        let mut details = to_smanga(&title);
        details.initialized = true;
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
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let html = self.get_html(&format!("{BASE_URL}{}", chapter.url)).await?;
        let pages = extract_next_js(&html, &["initialPages"])
            .and_then(|value| serde_json::from_value::<ReaderDto>(value).ok())
            .map_or_else(Vec::new, |reader| reader.initial_pages);
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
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
    use crate::dto::NameDto;

    fn title() -> TitleDto {
        TitleDto {
            url: "/title/demo".to_owned(),
            title: "Demo".to_owned(),
            alt_titles: Vec::new(),
            poster: Some("https://x/1.webp".to_owned()),
            type_label: Some("Manhwa".to_owned()),
            status: Some("releasing".to_owned()),
            genres: vec![
                NameDto {
                    title: "Drama".to_owned(),
                },
                NameDto {
                    title: "Manhwa".to_owned(),
                },
            ],
            authors: vec![NameDto {
                title: "Updating".to_owned(),
            }],
            artists: Vec::new(),
            synopsis_html: Some("<p>Hello</p>".to_owned()),
            chapters: Vec::new(),
        }
    }

    #[test]
    fn maps_the_title_fields() {
        let manga = to_smanga(&title());
        assert_eq!(manga.url, "/title/demo");
        assert_eq!(manga.thumbnail_url.as_deref(), Some("https://x/1.webp"));
        assert_eq!(manga.author.as_deref(), Some("Updating"));
        assert_eq!(manga.artist, None);
        assert_eq!(manga.genre.as_deref(), Some("Manhwa, Drama"));
        assert_eq!(manga.status, 1);
        assert_eq!(manga.description.as_deref(), Some("Hello"));
    }

    #[test]
    fn maps_the_chapter_fields() {
        let chapter = ChapterDto {
            id: "6b0d8fb24ed36e481ab61a79".to_owned(),
            number: 8.0,
            name: Some("Ch.8".to_owned()),
            source: Some("MANGAHUB".to_owned()),
        };
        let parsed = to_schapter(&chapter, "/title/demo");
        assert_eq!(parsed.url, "/title/demo/chapter/6b0d8fb24ed36e481ab61a79");
        assert_eq!(parsed.name, "Chapter 8");
        assert_eq!(parsed.chapter_number, 8.0);
        assert_eq!(parsed.scanlator.as_deref(), Some("MANGAHUB"));
        assert_eq!(parsed.date_upload, 1_796_050_866_000);
    }

    #[test]
    fn keeps_the_subtitle_after_the_colon() {
        let chapter = ChapterDto {
            id: "6af6624bb84cd0237bc34c0b".to_owned(),
            number: 7.5,
            name: Some("Chapter 7.5: [Uncensored]".to_owned()),
            source: None,
        };
        assert_eq!(chapter_name(&chapter), "Chapter 7.5: [Uncensored]");
        let chapter = ChapterDto {
            id: "6af6624bb84cd0237bc34c0b".to_owned(),
            number: 39.0,
            name: Some("Ch.39".to_owned()),
            source: None,
        };
        assert_eq!(chapter_name(&chapter), "Chapter 39");
    }

    #[test]
    fn formats_a_whole_chapter_number_without_a_decimal() {
        assert_eq!(chapter_number_text(8.0), "8");
        assert_eq!(chapter_number_text(7.5), "7.5");
        assert_eq!(chapter_number_text(53.3), "53.3");
    }

    #[test]
    fn builds_the_titles_url_with_the_sort_and_page() {
        let url = Lgbtoon::titles_url(2, "views_7d:desc").unwrap();
        assert_eq!(
            url.as_str(),
            "https://lgbtoon.com/api/titles?sort=views_7d%3Adesc&page=2&limit=24"
        );
    }

    #[test]
    fn adds_the_subgenre_only_when_one_is_selected() {
        let mut url = Lgbtoon::titles_url(1, "views_7d:desc").unwrap();
        Lgbtoon::add_subgenre(&mut url, None);
        assert!(!url.as_str().contains("demographics"));
        Lgbtoon::add_subgenre(&mut url, Some("boys-love"));
        assert!(url.as_str().ends_with("&demographics=boys-love"));
    }
}
