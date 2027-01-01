#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod filters;
mod labels;
mod settings;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    ChapterDetails, ChapterItem, ChapterListResponse, ListingResponse, SingleChapterResponse,
    SingleMangaResponse, TopViewsResponse,
};
use crate::settings::Settings;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 1_900_395_790_630_760_038;
const CDN_URL: &str = "https://cdn.zonatmo.to";
const CHAPTERS_PER_PAGE: &str = "50";

const OKHTTP_QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*');

pub struct ZonatmoTo {
    info: SourceInfo,
    net: Net,
    settings: Settings,
}

impl ZonatmoTo {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Zonatmo.to (unoriginal)".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Zonatmo.to (unoriginal) ({})", lang.to_uppercase()),
                base_url: Some(settings::MIRRORS[0].to_owned()),
                home_url: Some(settings::MIRRORS[0].to_owned()),
            },
            net,
            settings: Settings::new(),
        }
    }

    fn base_url(&self) -> String {
        self.settings.base_url()
    }

    fn api_url(&self) -> String {
        format!("{}/wp-api/api", self.base_url())
    }

    fn uploads_url(&self) -> String {
        format!("{}/wp-content/uploads", self.base_url())
    }

    fn encode(value: &str) -> String {
        utf8_percent_encode(value, OKHTTP_QUERY_SET).to_string()
    }

    fn query(params: &[(&str, String)]) -> String {
        params
            .iter()
            .map(|(key, value)| format!("{}={}", Self::encode(key), Self::encode(value)))
            .collect::<Vec<_>>()
            .join("&")
    }

    async fn get<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let body = self.net.send(Request::get(url)).await?.success()?.text();
        serde_json::from_str(&body).map_err(|error| SourceError::Other(error.to_string()))
    }

    fn to_smangas(&self, items: &[dto::Manga]) -> Vec<SManga> {
        let uploads = self.uploads_url();
        items
            .iter()
            .filter_map(|manga| manga.to_smanga(filters::GENRES, &uploads))
            .collect()
    }

    async fn search_page(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut params: Vec<(&str, String)> = vec![("page", page.to_string())];
        for value in filters::checked(changes, filters::GENRE_POSITION, filters::GENRES) {
            params.push(("genres[]", value.to_owned()));
        }
        for value in filters::checked(changes, filters::TYPE_POSITION, filters::TYPES) {
            params.push(("type[]", value.to_owned()));
        }
        for value in filters::checked(changes, filters::STATUS_POSITION, filters::STATUSES) {
            params.push(("status[]", value.to_owned()));
        }
        let trimmed = query.trim();
        if trimmed.is_empty() {
            params.push(("orderBy", "post_modified".to_owned()));
        } else {
            params.push(("search", trimmed.to_owned()));
        }
        let url = format!("{}/listing/manga?{}", self.api_url(), Self::query(&params));
        let response: ListingResponse = self.get(&url).await?;
        let data = response.data;
        let mangas = data
            .as_ref()
            .map_or_else(Vec::new, |data| self.to_smangas(&data.items));
        let has_next_page = data
            .as_ref()
            .and_then(|data| data.pagination.as_ref())
            .is_some_and(dto::Pagination::has_next);
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn details(&self, manga_url: &str) -> Result<SManga, SourceError> {
        let response: SingleMangaResponse = self.get(manga_url).await?;
        let found = response
            .data
            .ok_or_else(|| SourceError::Other("Unable to parse manga details".to_owned()))?;
        self.to_smangas(std::slice::from_ref(&found))
            .into_iter()
            .next()
            .ok_or_else(|| SourceError::Other("Unable to parse manga details".to_owned()))
    }

    async fn chapters(
        &self,
        manga_url: &str,
        manga_slug: &str,
    ) -> Result<Vec<SChapter>, SourceError> {
        let first: ChapterListResponse = self
            .get(&format!(
                "{manga_url}/chapters?{}",
                Self::query(&[
                    ("page", "1".to_owned()),
                    ("postsPerPage", CHAPTERS_PER_PAGE.to_owned()),
                    ("order", "asc".to_owned()),
                ])
            ))
            .await?;
        let total_pages = first
            .data
            .as_ref()
            .and_then(|data| data.pagination.as_ref())
            .map_or(1, dto::Pagination::total_pages);
        let mut items: Vec<ChapterItem> = first
            .data
            .as_ref()
            .map_or_else(Vec::new, |data| data.items.clone());
        for page in 2..=total_pages {
            let response: ChapterListResponse = self
                .get(&format!(
                    "{manga_url}/chapters?{}",
                    Self::query(&[
                        ("postsPerPage", CHAPTERS_PER_PAGE.to_owned()),
                        ("order", "asc".to_owned()),
                        ("page", page.to_string()),
                    ])
                ))
                .await?;
            if let Some(data) = response.data {
                items.extend(data.items);
            }
        }
        let mut seen: Vec<i64> = Vec::new();
        let mut chapters: Vec<SChapter> = Vec::new();
        for item in &items {
            if seen.contains(&item.id) {
                continue;
            }
            seen.push(item.id);
            chapters.push(item.to_schapter(manga_slug));
        }
        chapters.sort_by(|left, right| right.chapter_number.total_cmp(&left.chapter_number));
        Ok(chapters)
    }

    fn cdn_image_url(jit: &str, image: &str) -> String {
        format!("{CDN_URL}/manga/{jit}/{image}")
    }
}

#[async_trait]
impl Source for ZonatmoTo {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filters())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.settings.preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.settings.set(position, value);
        Ok(self.settings.preferences())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{}/tops/views/month?{}",
            self.api_url(),
            Self::query(&[
                ("postType", "any".to_owned()),
                ("postsPerPage", "50".to_owned()),
            ])
        );
        let response: TopViewsResponse = self.get(&url).await?;
        let mangas = response
            .data
            .as_ref()
            .map_or_else(Vec::new, |data| self.to_smangas(&data.items));
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_page(page, "", &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && url.host_str().is_some_and(|h| {
                matches!(h.trim_start_matches("www."), "zonatmo.to" | "otakuteca.net")
            })
            && let Some(mut path) = url.path_segments()
            && path.next() == Some("manga")
            && let Some(slug) = path.next().filter(|s| !s.is_empty())
        {
            let mut manga = self
                .details(&format!("{}/single/manga/{slug}", self.api_url()))
                .await?;
            manga.initialized = true;
            return Ok(MangasPage {
                mangas: vec![manga],
                has_next_page: false,
            });
        }
        self.search_page(page, query, changes).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga.url.clone();
        let manga_url = format!("{}/single/manga/{slug}", self.api_url());
        let details = if fetch_details {
            self.details(&manga_url).await?
        } else {
            manga
        };
        let updated = if fetch_chapters {
            self.chapters(&manga_url, &slug).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: SManga {
                initialized: true,
                ..details
            },
            chapters: updated,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.base_url();
        let manga_url = manga.map(|manga| format!("{base}/manga/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_url(&base, &chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (manga_slug, chapter_slug) = chapter_slugs(&self.base_url(), &chapter.url)?;
        let response: SingleChapterResponse = self
            .get(&format!(
                "{}/single/manga/{manga_slug}/{chapter_slug}",
                self.api_url()
            ))
            .await?;
        let details: ChapterDetails = response
            .data
            .and_then(|data| data.chapter)
            .ok_or_else(|| SourceError::Other("Unable to parse chapter pages".to_owned()))?;
        Ok(details
            .images_sorted()
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(Self::cdn_image_url(details.jit(), image)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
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

fn chapter_slugs(base: &str, url: &str) -> Result<(String, String), SourceError> {
    let invalid = || SourceError::Other("Unable to parse chapter pages".to_owned());
    let resolved = Url::parse(base)
        .map_err(|_error| invalid())?
        .join(url)
        .map_err(|_error| invalid())?;
    let segments: Vec<&str> = resolved
        .path_segments()
        .map_or_else(Vec::new, Iterator::collect);
    let pairs: Vec<&str> = segments
        .into_iter()
        .filter(|segment| !segment.is_empty())
        .collect();
    match pairs.split_at_checked(pairs.len().saturating_sub(2)) {
        Some((_, [manga, chapter])) => Ok(((*manga).to_owned(), (*chapter).to_owned())),
        _ => Err(invalid()),
    }
}

fn chapter_url(base: &str, url: &str) -> String {
    let mut parts = url.splitn(2, '/');
    let (Some(manga), Some(chapter)) = (parts.next(), parts.next()) else {
        return base.to_owned();
    };
    format!("{base}/manga/{manga}/{chapter}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_urls_need_both_segments() {
        assert_eq!(
            chapter_url("https://zonatmo.to", "circles/epilogo#510493"),
            "https://zonatmo.to/manga/circles/epilogo#510493"
        );
        assert_eq!(
            chapter_url("https://zonatmo.to", "circles"),
            "https://zonatmo.to"
        );
    }

    #[test]
    fn chapter_slugs_drop_the_fragment_and_the_host() {
        assert_eq!(
            chapter_slugs("https://zonatmo.to", "circles/epilogo#510493").unwrap(),
            ("circles".to_owned(), "epilogo".to_owned())
        );
        assert!(chapter_slugs("https://zonatmo.to", "").is_err());
    }

    #[test]
    fn cdn_urls_keep_the_jit_path() {
        assert_eq!(
            ZonatmoTo::cdn_image_url("a/b", "1.webp"),
            "https://cdn.zonatmo.to/manga/a/b/1.webp"
        );
    }

    #[test]
    fn query_values_are_okhttp_encoded() {
        assert_eq!(ZonatmoTo::encode("genres[]"), "genres%5B%5D");
        assert_eq!(
            ZonatmoTo::query(&[("page", "2".to_owned()), ("order", "asc".to_owned())]),
            "page=2&order=asc"
        );
    }
}
