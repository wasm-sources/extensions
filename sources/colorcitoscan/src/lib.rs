mod date;
mod dto;
mod filters;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    ChapterThumbnail, ContentRating, Fetched, Filter, FilterChange, MangaStats, MangaUpdate,
    MangasPage, Page, PrefValue, Preference, SChapter, SManga, Source, SourceError, SourceInfo,
    UpdateStrategy,
};
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use ext_common::{Net, Request};
use serde_json::Map;
use tokio::sync::mpsc::Sender;

use crate::date::parse_instant;
use crate::dto::{ComicData, ComicsResponse, ProjectDetails, ProjectDetailsResponse, ReaderDto};
use crate::filters::{
    filter_list, genre_selection, selected_status, selected_type, sort_selection,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://coloresito.site";
pub const COLORCITO_SCAN_ID: i64 = 1_261_665_235_729_689_526;
pub const COLORCITO_TOONS_ID: i64 = 4_591_173_925_927_777_888;
const UNKNOWN: i32 = 0;
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const CANCELLED: i32 = 5;
const ON_HIATUS: i32 = 6;
const DROPPED: i32 = 7;
const THUMBNAIL_RATIO: f64 = 670.0 / 364.0;

pub struct ColorcitoScan {
    info: SourceInfo,
    base_url: String,
    net: Net,
    _now: Clock,
}

impl ColorcitoScan {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self::with_site(
            COLORCITO_SCAN_ID,
            "Colorcito Scan",
            lang,
            BASE_URL,
            net,
            now,
        )
    }

    #[must_use]
    pub fn with_site(
        id: i64,
        name: &str,
        lang: &str,
        base_url: &str,
        net: Net,
        now: Clock,
    ) -> Self {
        Self {
            info: SourceInfo {
                id,
                name: name.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{name} ({})", lang.to_uppercase()),
                base_url: Some(base_url.to_owned()),
                home_url: Some(base_url.to_owned()),
            },
            base_url: base_url.to_owned(),
            net,
            _now: now,
        }
    }

    async fn get_comics(&self) -> Result<Vec<ComicData>, SourceError> {
        let url = format!("{}/api/comics", self.base_url);
        let response = self.net.send(Request::get(url)).await?.success()?;
        let parsed: ComicsResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(parsed.response)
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

fn to_manga(comic: &ComicData) -> SManga {
    SManga {
        url: format!("/ver/{}", comic.slug),
        title: Some(comic.name.clone()),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: UNKNOWN,
        thumbnail_url: comic.url_img.clone(),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

fn status_of(state: Option<&str>) -> i32 {
    let Some(state) = state else {
        return UNKNOWN;
    };
    match state.to_lowercase().as_str() {
        "en emision" | "en emisión" => ONGOING,
        "finalizado" => COMPLETED,
        "en pausa" => ON_HIATUS,
        "cancelado" => CANCELLED,
        "abandonado" => DROPPED,
        _ => UNKNOWN,
    }
}

fn join_names(names: &[crate::dto::Named]) -> Option<String> {
    let joined = names
        .iter()
        .filter_map(|named| named.name.as_deref())
        .collect::<Vec<_>>()
        .join(", ");
    (!joined.trim().is_empty()).then_some(joined)
}

fn project_manga(project: &ProjectDetails) -> SManga {
    let alt_titles = project
        .alternative_name
        .as_deref()
        .filter(|name| name.chars().any(char::is_alphanumeric))
        .map_or_default(|name| vec![name.to_owned()]);
    let first_origin = project
        .origins
        .iter()
        .filter_map(|item| item.origin.as_ref())
        .find_map(|named| named.name.as_deref());
    let original_language = first_origin
        .map(|name| name.split(' ').next().unwrap_or(name))
        .and_then(comic_type_language)
        .map(str::to_owned);
    let content_rating = project
        .origins
        .iter()
        .filter_map(|item| item.origin.as_ref())
        .filter_map(|named| named.name.as_deref())
        .any(|name| name.contains("+19"))
        .then_some(ContentRating::Adults);
    let description = project
        .sinopsis
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(ext_common::markdown::escape_markdown);
    SManga {
        url: format!("/ver/{}", project.slug),
        title: Some(project.name.clone()),
        alt_titles,
        banner: project.banner.clone().filter(|b| !b.trim().is_empty()),
        artist: join_names(&project.artists),
        author: join_names(&project.autors),
        description,
        genre: Some(project.genre_names().join(", ")),
        original_language,
        content_rating,
        rating: project
            .average_rating
            .and_then(|value| rating_from_scale(value, 5.0, project.rating_count)),
        stats: MangaStats {
            views: project.trending.as_ref().map(|t| t.visitas),
            ..MangaStats::default()
        },
        status: status_of(
            project
                .state
                .as_ref()
                .and_then(|state| state.estado.as_deref()),
        ),
        thumbnail_url: project.url_img.clone(),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    }
}

fn project_chapters(project: &ProjectDetails) -> Vec<SChapter> {
    project
        .last_chapters
        .iter()
        .map(|chapter| SChapter {
            url: format!("/ver/{}/{}", project.slug, chapter.slug),
            name: match chapter.num.as_deref() {
                Some(number) if !number.trim().is_empty() => format!("Capítulo {number}"),
                _ => chapter.slug.clone(),
            },
            date_upload: parse_instant(chapter.created_at.as_deref()),
            chapter_number: -1.0,
            number: chapter
                .num
                .as_deref()
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|n| n.is_finite())
                .map(chapter_number_string),
            scanlator: chapter.name.clone().filter(|name| !name.trim().is_empty()),
            thumbnail: chapter
                .portada
                .as_deref()
                .filter(|u| !u.trim().is_empty())
                .and_then(|u| ChapterThumbnail::clamped(u, THUMBNAIL_RATIO)),
            memo: Map::new(),
            ..Default::default()
        })
        .collect()
}

fn sort_by_views(comics: &mut [&ComicData], ascending: bool) {
    if ascending {
        comics.sort_by_key(|comic| comic.views());
    } else {
        comics.sort_by_key(|comic| std::cmp::Reverse(comic.views()));
    }
}

fn sort_by_updated(comics: &mut [&ComicData], ascending: bool) {
    let key = |comic: &&ComicData| parse_instant(comic.actualizacion_cap.as_deref());
    if ascending {
        comics.sort_by_key(key);
    } else {
        comics.sort_by_key(|comic| std::cmp::Reverse(key(comic)));
    }
}

fn sort_by_name(comics: &mut [&ComicData], ascending: bool) {
    let mut keyed: Vec<(String, &ComicData)> = comics
        .iter()
        .map(|comic| (comic.name.to_lowercase(), *comic))
        .collect();
    if ascending {
        keyed.sort_by(|left, right| left.0.cmp(&right.0));
    } else {
        keyed.sort_by(|left, right| right.0.cmp(&left.0));
    }
    for (slot, (_, comic)) in comics.iter_mut().zip(keyed) {
        *slot = comic;
    }
}

fn sort_by_rating(comics: &mut [&ComicData], ascending: bool) {
    let key = |comic: &&ComicData| comic.average_rating.unwrap_or(0.0);
    if ascending {
        comics.sort_by(|left, right| key(left).total_cmp(&key(right)));
    } else {
        comics.sort_by(|left, right| key(right).total_cmp(&key(left)));
    }
}

fn to_page(comics: &[&ComicData]) -> MangasPage {
    MangasPage {
        mangas: comics.iter().map(|comic| to_manga(comic)).collect(),
        has_next_page: false,
    }
}

fn slug_of(manga_url: &str) -> String {
    manga_url
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_owned()
}

#[async_trait]
impl Source for ColorcitoScan {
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let comics = self.get_comics().await?;
        let mut sorted: Vec<&ComicData> = comics.iter().collect();
        sort_by_views(&mut sorted, false);
        Ok(to_page(&sorted))
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let comics = self.get_comics().await?;
        let mut sorted: Vec<&ComicData> = comics.iter().collect();
        sort_by_updated(&mut sorted, false);
        Ok(to_page(&sorted))
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let comics = self.get_comics().await?;
        let mut selected: Vec<&ComicData> = comics.iter().collect();

        let trimmed = query.trim();
        if !trimmed.is_empty() {
            selected.retain(|comic| comic.contains_query(trimmed));
        }
        if let Some(status) = selected_status(changes) {
            selected.retain(|comic| comic.state_id == Some(status));
        }
        if let Some(kind) = selected_type(changes) {
            selected.retain(|comic| {
                comic
                    .origin_names()
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(kind))
            });
        }
        let (included, excluded) = genre_selection(changes);
        if !included.is_empty() {
            selected.retain(|comic| {
                let genres = comic.genre_names();
                included.iter().all(|genre| genres.contains(genre))
            });
        }
        if !excluded.is_empty() {
            selected.retain(|comic| {
                let genres = comic.genre_names();
                !excluded.iter().any(|genre| genres.contains(genre))
            });
        }

        let (index, ascending) = sort_selection(changes);
        match index {
            0 => sort_by_views(&mut selected, ascending),
            1 => sort_by_updated(&mut selected, ascending),
            2 => sort_by_name(&mut selected, ascending),
            3 => sort_by_rating(&mut selected, ascending),
            _ => {}
        }

        Ok(to_page(&selected))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = slug_of(&manga.url);
        let url = format!("{}/api/showProject/{slug}", self.base_url);
        let response = self.net.send(Request::get(url)).await?.success()?;
        let parsed: ProjectDetailsResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let project = parsed.response;
        Ok(MangaUpdate {
            manga: project_manga(&project),
            chapters: project_chapters(&project),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{}{}", self.base_url, manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{}{}", self.base_url, chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{}{}", self.base_url, chapter.url);
        let response = self.net.send(Request::get(url)).await?.success()?;
        let content_type = response
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            .map_or("text/html", |(_, v)| v.as_str());
        let reader: ReaderDto = ext_common::nextjs::extract(content_type, &response.body, |val| {
            val.as_object()
                .is_some_and(|obj| obj.contains_key("isLocked"))
        })?;
        let images: Vec<String> = reader
            .pages
            .as_ref()
            .and_then(|pages| serde_json::from_str(&pages.url_img).ok())
            .unwrap_or_default();
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image),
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_follow_the_original_labels() {
        assert_eq!(status_of(Some("Finalizado")), COMPLETED);
        assert_eq!(status_of(Some("En emisión")), ONGOING);
        assert_eq!(status_of(Some("En emision")), ONGOING);
        assert_eq!(status_of(Some("En pausa")), ON_HIATUS);
        assert_eq!(status_of(Some("Abandonado")), DROPPED);
        assert_eq!(status_of(None), UNKNOWN);
    }
}
