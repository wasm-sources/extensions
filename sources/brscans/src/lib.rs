#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterPagesDto, ManhwaDto, ManhwaPageDto, Variant};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://brscans.vercel.app";
const API_URL: &str = "https://3wzrvo9ltl.execute-api.sa-east-1.amazonaws.com/dev";
const SOURCE_ID: i64 = 1_420_003_550_573_697_308;

pub struct BRScans {
    info: SourceInfo,
    net: Net,
}

impl BRScans {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "BRScans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("BRScans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn read<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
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

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let mut segments = url.path_segments().into_iter().flatten();
        if segments.next() != Some("manga") {
            return Ok(None);
        }
        let Some(id) = segments.next().and_then(|id| id.parse::<i64>().ok()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/manga/{id}"),
            ..SManga::default()
        };
        let update = self.manga_update(manga, Vec::new(), true, false).await?;
        Ok(Some(update.manga))
    }
}

fn manga_id(manga: &SManga) -> Result<String, SourceError> {
    let url = Url::parse(&BRScans::manga_url(manga))
        .map_err(|error| SourceError::Other(format!("invalid manga url: {error}")))?;
    url.path_segments()
        .and_then(|mut segments| segments.nth(1))
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other("missing manga id".to_owned()))
}

fn chapter_id(chapter: &SChapter) -> Result<String, SourceError> {
    let url = Url::parse(&BRScans::chapter_url(chapter))
        .map_err(|error| SourceError::Other(format!("invalid chapter url: {error}")))?;
    let variant = url
        .query_pairs()
        .find(|(key, _)| key == "variant")
        .map(|(_, value)| value.into_owned())
        .ok_or_else(|| SourceError::Other("missing chapter variant".to_owned()))?;
    let _ = Variant::from_key(&variant)
        .ok_or_else(|| SourceError::Other(format!("unknown chapter variant {variant}")))?;
    url.path_segments()
        .and_then(|mut segments| segments.next_back())
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other("missing chapter id".to_owned()))
}

fn chapter_variant(chapter: &SChapter) -> Result<Variant, SourceError> {
    let url = Url::parse(&BRScans::chapter_url(chapter))
        .map_err(|error| SourceError::Other(format!("invalid chapter url: {error}")))?;
    url.query_pairs()
        .find(|(key, _)| key == "variant")
        .and_then(|(_, value)| Variant::from_key(&value))
        .ok_or_else(|| SourceError::Other("unknown chapter variant".to_owned()))
}

#[async_trait]
impl Source for BRScans {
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
        let mangas: Vec<ManhwaDto> = self.read(&format!("{API_URL}/manhwas/top/")).await?;
        Ok(MangasPage {
            mangas: mangas.iter().map(ManhwaDto::to_smanga).collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let data: ManhwaPageDto = self
            .read(&format!("{API_URL}/manhwas/?page={page}"))
            .await?;
        Ok(MangasPage {
            mangas: data.results.iter().map(ManhwaDto::to_smanga).collect(),
            has_next_page: data.next.is_some(),
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = self.get_manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let mut url = Url::parse(&format!("{API_URL}/manhwas/search/"))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        url.query_pairs_mut().append_pair("query", query);
        let mangas: Vec<ManhwaDto> = self.read(url.as_str()).await?;
        Ok(MangasPage {
            mangas: mangas.iter().map(ManhwaDto::to_smanga).collect(),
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
        let id = manga_id(&manga)?;
        let data: ManhwaDto = self.read(&format!("{API_URL}/manhwas/{id}/")).await?;
        let mut details = data.to_smanga();
        details.initialized = true;
        let manga_url = manga.url.clone();
        let chapters = data
            .chapters
            .iter()
            .rev()
            .flat_map(|chapter| {
                let url = manga_url.clone();
                Variant::ALL
                    .into_iter()
                    .map(move |variant| chapter.to_schapter(&url, variant))
            })
            .collect();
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let variant = chapter_variant(chapter)?;
        let id = chapter_id(chapter)?;
        let data: ChapterPagesDto = self.read(&format!("{API_URL}/chapters/{id}/")).await?;
        Ok(data
            .pages
            .iter()
            .filter_map(|page| page.image_url(variant))
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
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

    fn chapter(url: &str) -> SChapter {
        SChapter {
            url: url.to_owned(),
            ..SChapter::default()
        }
    }

    #[test]
    fn manga_ids_come_from_the_second_path_segment() {
        let manga = SManga {
            url: "/manga/129".to_owned(),
            ..SManga::default()
        };
        assert_eq!(manga_id(&manga).unwrap(), "129");
        let missing = SManga {
            url: "/manga".to_owned(),
            ..SManga::default()
        };
        assert!(manga_id(&missing).is_err());
    }

    #[test]
    fn chapter_ids_come_from_the_last_path_segment() {
        assert_eq!(
            chapter_id(&chapter("/manga/129/chapter/9991?variant=translated")).unwrap(),
            "9991"
        );
        assert!(chapter_id(&chapter("/manga/129/chapter/9991")).is_err());
        assert!(chapter_id(&chapter("/manga/129/chapter/9991?variant=nope")).is_err());
    }

    #[test]
    fn chapter_variants_are_read_from_the_query() {
        assert_eq!(
            chapter_variant(&chapter("/manga/129/chapter/9991?variant=raw"))
                .unwrap()
                .label(),
            "Sem texto"
        );
        assert!(chapter_variant(&chapter("/manga/129/chapter/9991")).is_err());
    }

    #[tokio::test]
    async fn manga_by_url_accepts_only_manga_paths_on_the_site() {
        let source = BRScans::new("pt-BR", Net::Tape("unused".into()), Arc::new(|| 0));
        let own = Url::parse("https://brscans.vercel.app/manga/12").unwrap();
        let other = Url::parse("https://example.com/manga/12").unwrap();
        let not_manga = Url::parse("https://brscans.vercel.app/chapter/12").unwrap();
        let not_id = Url::parse("https://brscans.vercel.app/manga/abc").unwrap();
        assert!(source.get_manga_by_url(&other).await.unwrap().is_none());
        assert!(source.get_manga_by_url(&not_manga).await.unwrap().is_none());
        assert!(source.get_manga_by_url(&not_id).await.unwrap().is_none());
        assert!(source.get_manga_by_url(&own).await.is_err());
    }
}
