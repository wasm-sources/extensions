mod html;
mod markdown;
mod parse;
mod search;

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::MarkdownDescription;
use crate::parse::{Gallery, GalleryDto, Picture, parse_gallery, parse_listing};
use crate::search::search_key;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.sxypix.com";
const SOURCE_ID: i64 = 2_675_708_767_508_746_065;
const IMAGE_HOST_KEY: &str = "x";
const UPLOADER_ID_KEY: &str = "aid";
const RESIGN_LIMIT: usize = 5;
const SORTS: [(&str, &str); 4] = [
    ("Trend", "trend"),
    ("Latest", "latest"),
    ("Likes", "likes"),
    ("Views", "views"),
];
const PERIODS: [(&str, &str); 4] = [
    ("Week", "week"),
    ("All time", "all"),
    ("Day", "day"),
    ("Month", "month"),
];

pub struct SxyPix {
    info: SourceInfo,
    net: Net,
    now: Clock,
    resigned: Mutex<Resigned>,
}

#[derive(Default)]
struct Resigned {
    galleries: HashMap<String, HashMap<String, Picture>>,
    order: VecDeque<String>,
}

impl Resigned {
    fn get(&self, gallery: &str, photo: &str) -> Option<&Picture> {
        self.galleries.get(gallery)?.get(photo)
    }

    fn put(&mut self, gallery: String, pictures: HashMap<String, Picture>) {
        if self.galleries.insert(gallery.clone(), pictures).is_some() {
            return;
        }
        self.order.push_back(gallery);
        while self.order.len() > RESIGN_LIMIT {
            if let Some(oldest) = self.order.pop_front() {
                self.galleries.remove(&oldest);
            }
        }
    }
}

impl SxyPix {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "SxyPix".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("SxyPix ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            resigned: Mutex::new(Resigned::default()),
        }
    }

    fn site_url(segments: &[&str]) -> Result<Url, SourceError> {
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?
            .extend(segments);
        Ok(url)
    }

    fn manga_url(manga: &SManga) -> Result<String, SourceError> {
        Ok(Self::site_url(&["w", &manga.url])?.to_string())
    }

    fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
        Ok(Self::site_url(&["w", &chapter.url])?.to_string())
    }

    async fn get_listing(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        let first: String = url
            .path_segments()
            .and_then(|mut segments| segments.next())
            .unwrap_or_default()
            .to_owned();
        let mut target = url.clone();
        target
            .path_segments_mut()
            .map_err(|()| SourceError::Other("listing url cannot be a base".to_owned()))?
            .push(&page.to_string());
        let sent = self.net.send(Request::get(target.to_string())).await;
        let response = match sent.map(Response::success) {
            Ok(response) => response?,
            Err(SourceError::Http { code: 404 }) if first == "s" => {
                return Ok(MangasPage {
                    mangas: Vec::new(),
                    has_next_page: false,
                });
            }
            Err(error) => return Err(error),
        };
        parse_listing(&response.text(), &response.url, page)
    }

    async fn gallery_pictures(
        &self,
        image_host: &str,
        uploader_id: &str,
        gallery_id: &str,
    ) -> Result<Vec<Picture>, SourceError> {
        let body = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs([
                ("x", image_host),
                ("aid", uploader_id),
                ("ghash", gallery_id),
            ])
            .finish();
        let request = Request::post(
            Self::site_url(&["php", "gall.php"])?.to_string(),
            body.into_bytes(),
        )
        .header("Content-Type", "application/x-www-form-urlencoded");
        let response = self.net.send(request).await?.success()?;
        let dto: GalleryDto = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid gallery json: {error}")))?;
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        dto.pictures(&base)
    }

    async fn cover(
        &self,
        gallery: &Gallery,
        manga: &SManga,
    ) -> Result<Option<Picture>, SourceError> {
        let pictures = self
            .gallery_pictures(&gallery.image_host, &gallery.uploader_id, &manga.url)
            .await?;
        let cover_id = manga.thumbnail_url.as_deref().and_then(cover_id_of);
        let picture = cover_id
            .as_ref()
            .and_then(|id| pictures.iter().find(|picture| &picture.id == id))
            .or_else(|| pictures.first())
            .cloned();
        Ok(picture)
    }

    async fn fetch_signed(&self, url: &str) -> Result<Fetched, SourceError> {
        let response = self.net.send(Request::get(url.to_owned())).await?;
        let response = if response.code == 403 {
            match self.resigned_url(url).await? {
                Some(next) => self.net.send(Request::get(next)).await?,
                None => response,
            }
        } else {
            response
        };
        Ok(response.success()?.into_fetched())
    }

    async fn resigned_url(&self, stale: &str) -> Result<Option<String>, SourceError> {
        let Ok(parsed) = Url::parse(stale) else {
            return Ok(None);
        };
        let segments: Vec<String> = parsed
            .path_segments()
            .map_or_default(|segments| segments.map(str::to_owned).collect());
        if segments.len() != 7
            || !segments
                .first()
                .ok_or(SourceError::NotFound)?
                .starts_with("pixi")
        {
            return Ok(None);
        }
        let size = segments.get(3).ok_or(SourceError::NotFound)?.clone();
        let uploader_id = segments.get(4).ok_or(SourceError::NotFound)?.clone();
        let gallery_id = segments.get(5).ok_or(SourceError::NotFound)?.clone();
        let photo_id = segments
            .get(6)
            .ok_or(SourceError::NotFound)?
            .split('.')
            .next()
            .unwrap_or_default()
            .to_owned();
        let now = (self.now)();
        let cached = self
            .resigned
            .lock()
            .ok()
            .and_then(|cache| cache.get(&gallery_id, &photo_id).cloned())
            .filter(|picture| {
                !picture.is_expired(now)
                    && picture.original_url != stale
                    && picture.medium_url != stale
            });
        let picture = if let Some(picture) = cached {
            Some(picture)
        } else {
            let host = parsed
                .host_str()
                .unwrap_or_default()
                .split('.')
                .next()
                .unwrap_or_default()
                .to_owned();
            let pictures = self
                .gallery_pictures(&host, &uploader_id, &gallery_id)
                .await?;
            let by_id: HashMap<String, Picture> = pictures
                .into_iter()
                .map(|picture| (picture.id.clone(), picture))
                .collect();
            let picture = by_id.get(&photo_id).cloned();
            if let Ok(mut cache) = self.resigned.lock() {
                cache.put(gallery_id, by_id);
            }
            picture
        };
        let picture = picture
            .ok_or_else(|| SourceError::Other("Picture removed from the gallery".to_owned()))?;
        Ok(Some(if size == "o" {
            picture.original_url
        } else {
            picture.medium_url
        }))
    }
}

fn cover_id_of(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let last = parsed.path_segments()?.next_back()?;
    Some(last.split('.').next()?.to_owned())
}

fn select_value(
    changes: &[FilterChange],
    position: i32,
    options: &[(&str, &str)],
) -> Result<String, SourceError> {
    let state = changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .unwrap_or(0);
    usize::try_from(state)
        .ok()
        .and_then(|index| options.get(index))
        .map(|(_, value)| (*value).to_owned())
        .ok_or_else(|| SourceError::Other(format!("invalid filter selection {state}")))
}

fn joined(names: &[(String, String)]) -> Option<String> {
    let joined = names
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

#[async_trait]
impl Source for SxyPix {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sort".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Period (ignored with text search)".to_owned(),
                values: PERIODS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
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
        let url = Self::site_url(&["x", "trend", "week"])?;
        self.get_listing(&url, page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Self::site_url(&["x", "latest", "all"])?;
        self.get_listing(&url, page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = select_value(filters, 0, &SORTS)?;
        if query.trim().is_empty() {
            let period = select_value(filters, 1, &PERIODS)?;
            let url = Self::site_url(&["x", &sort, &period])?;
            return self.get_listing(&url, page).await;
        }
        let key = search_key(query);
        if key.is_empty() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let url = Self::site_url(&["s", &key, &sort])?;
        self.get_listing(&url, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::manga_url(&manga)?))
            .await?
            .success()?;
        let gallery = parse_gallery(&response.text(), &response.url)?;
        let cover = if fetch_details {
            self.cover(&gallery, &manga).await?
        } else {
            None
        };
        let mut builder = MarkdownDescription::default();
        builder.info(&gallery.facts);
        builder.links(&gallery.models, "Models");
        builder.links(&gallery.hashtags, "Tags");
        builder.links(gallery.uploader.as_slice(), "Uploaded by");
        let details = SManga {
            url: manga.url.clone(),
            title: Some(gallery.title.clone()),
            thumbnail_url: cover
                .as_ref()
                .map(|picture| picture.medium_url.clone())
                .or_else(|| manga.thumbnail_url.clone()),
            artist: None,
            author: joined(&gallery.models),
            description: builder.build(),
            genre: joined(&gallery.hashtags),
            status: 2,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            memo: serde_json::Map::new(),
            ..Default::default()
        };
        let mut memo = serde_json::Map::new();
        memo.insert(IMAGE_HOST_KEY.to_owned(), Value::String(gallery.image_host));
        memo.insert(
            UPLOADER_ID_KEY.to_owned(),
            Value::String(gallery.uploader_id),
        );
        let chapter = SChapter {
            url: manga.url,
            name: "Gallery".to_owned(),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: gallery.date_upload,
            memo,
            ..Default::default()
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url).transpose()?;
        let chapter_urls = chapters
            .iter()
            .map(Self::chapter_url)
            .map(|url| url.map(Some))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let image_host = chapter
            .memo
            .get(IMAGE_HOST_KEY)
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Other("missing image host".to_owned()))?;
        let uploader_id = chapter
            .memo
            .get(UPLOADER_ID_KEY)
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Other("missing uploader id".to_owned()))?;
        let pictures = self
            .gallery_pictures(image_host, uploader_id, &chapter.url)
            .await?;
        Ok(pictures
            .into_iter()
            .enumerate()
            .map(|(index, picture)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(picture.original_url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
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
        let fetched = self.fetch_signed(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_signed(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_urls_put_each_segment_behind_the_base() {
        assert_eq!(
            SxyPix::site_url(&["x", "trend", "week"])
                .map(|url| url.to_string())
                .ok()
                .as_deref(),
            Some("https://www.sxypix.com/x/trend/week")
        );
        assert_eq!(
            SxyPix::site_url(&["w", "/zzzz-missing"])
                .map(|url| url.to_string())
                .ok()
                .as_deref(),
            Some("https://www.sxypix.com/w/%2Fzzzz-missing")
        );
    }

    #[test]
    fn a_filter_state_picks_its_url_value() {
        let change = FilterChange {
            position: 0,
            select_state: Some(2),
            ..FilterChange::default()
        };
        assert_eq!(
            select_value(&[change], 0, &SORTS).ok().as_deref(),
            Some("likes")
        );
    }

    #[test]
    fn a_cover_id_is_the_thumbnail_file_name_without_its_extension() {
        assert_eq!(
            cover_id_of("https://x.sxypix.com/pixi/token/1/s/aid/ghash/abc123.jpg").as_deref(),
            Some("abc123")
        );
        assert_eq!(cover_id_of("not a url"), None);
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
