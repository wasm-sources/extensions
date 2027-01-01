use ext_common::Request;
use ext_common::api::{Fetched, MangasPage, SChapter, SourceError};
use ext_common::nextjs;
use scraper::{Html, Selector};
use serde::de::DeserializeOwned;
use serde_json::Value;
use url::Url;

use crate::MangaK;
use crate::dto::{
    ChapterData, ChapterPage, DataDto, GenreData, InitialManga, MangaItem, MangaPage, SearchData,
};
use crate::filters::Genre;

const FALLBACK_IMAGE_HOST: &str = "rx.rzyn.net";

pub(crate) fn other(error: impl std::fmt::Display) -> SourceError {
    SourceError::Other(error.to_string())
}

fn has_page_props(value: &Value) -> bool {
    value.get("pageProps").is_some()
}

pub(crate) fn is_retry_host(host: &str) -> bool {
    host.strip_prefix("rx.qvzr")
        .and_then(|rest| rest.strip_suffix(".org"))
        .is_some_and(|letter| letter.len() == 1 && letter.chars().all(|c| c.is_ascii_lowercase()))
}

impl MangaK {
    async fn get_json<T: DeserializeOwned>(&self, url: &Url) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        serde_json::from_str(&response.text()).map_err(other)
    }

    async fn get_data<T: DeserializeOwned>(&self, url: &Url) -> Result<T, SourceError> {
        self.get_json::<DataDto<T>>(url).await.map(|dto| dto.data)
    }

    async fn get_page<T: DeserializeOwned>(&self, url: &str) -> Result<Option<T>, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let content_type = response.header("content-type").unwrap_or_default();
        nextjs::extract_optional(content_type, &response.body, has_page_props)
    }

    pub async fn fetch_title(&self, url: &str) -> Result<Option<InitialManga>, SourceError> {
        let page: Option<MangaPage> = self.get_page(url).await?;
        Ok(page.and_then(|page| page.page_props.initial_manga))
    }

    pub async fn fetch_chapter_images(&self, url: &str) -> Result<Vec<String>, SourceError> {
        let page: Option<ChapterPage> = self.get_page(url).await?;
        let images = page
            .and_then(|page| page.page_props.initial_chapter)
            .and_then(|chapter| {
                if !chapter.images.is_empty() {
                    Some(chapter.images)
                } else if !chapter.pages.is_empty() {
                    Some(chapter.pages.into_iter().map(|item| item.url).collect())
                } else {
                    None
                }
            });
        images.ok_or_else(|| other("Could not find pages"))
    }

    pub async fn fetch_chapters(
        &self,
        id: &str,
        manga_slug: &str,
    ) -> Result<Vec<SChapter>, SourceError> {
        let mut url = self.api_url()?;
        url.path_segments_mut()
            .map_err(|()| other("cannot build the chapter path"))?
            .extend(["titles", id, "chapters"]);
        url.query_pairs_mut()
            .append_pair("cv", &(self.now)().to_string());
        let data: ChapterData = self.get_data(&url).await?;
        Ok(data
            .chapters
            .iter()
            .map(|chapter| chapter.to_chapter(manga_slug))
            .collect())
    }

    pub async fn fetch_genres(&self) -> Result<Vec<Genre>, SourceError> {
        let mut url = self.api_url()?;
        url.set_path("/genres");
        let data: GenreData = self.get_data(&url).await?;
        Ok(data
            .items
            .into_iter()
            .map(|item| Genre {
                name: item.name,
                slug: item.slug,
            })
            .collect())
    }

    pub async fn fetch_list(
        &self,
        params: Vec<(&'static str, String)>,
    ) -> Result<MangasPage, SourceError> {
        let mut url = self.api_url()?;
        url.set_path("/titles/search");
        url.query_pairs_mut().extend_pairs(params);
        let data: SearchData = self.get_data(&url).await?;
        Ok(MangasPage {
            mangas: data.items.iter().map(MangaItem::to_manga).collect(),
            has_next_page: data.pagination.has_next,
        })
    }

    pub async fn fetch_page_genres(&self, url: &str) -> Result<Vec<String>, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let selector =
            Selector::parse(r#"a[href^="/genres/"]"#).map_err(|_error| other("bad selector"))?;
        let mut genres: Vec<String> = Vec::new();
        for link in doc.select(&selector) {
            let text = link.text().collect::<String>().trim().to_owned();
            if !text.is_empty() && !genres.contains(&text) {
                genres.push(text);
            }
        }
        Ok(genres)
    }

    pub async fn fetch_plain(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    pub async fn fetch_retrying(&self, url: &str) -> Result<Fetched, SourceError> {
        let Ok(original) = Url::parse(url) else {
            return self.fetch_plain(url).await;
        };
        if !is_retry_host(original.host_str().unwrap_or_default()) {
            return self.fetch_plain(url).await;
        }
        let mut versioned = original.clone();
        let kept: Vec<(String, String)> = original
            .query_pairs()
            .filter(|(key, _)| key != "v")
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect();
        versioned
            .query_pairs_mut()
            .clear()
            .extend_pairs(kept)
            .append_pair("v", "1");
        for candidate in [original.clone(), versioned] {
            if let Ok(response) = self.net.send(Request::get(candidate.as_str())).await
                && response.is_success()
            {
                return Ok(response.into_fetched());
            }
        }
        let mut fallback = original;
        fallback
            .set_host(Some(FALLBACK_IMAGE_HOST))
            .map_err(other)?;
        self.fetch_plain(fallback.as_str()).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_hosts_match_the_qvzr_image_servers_only() {
        assert!(is_retry_host("rx.qvzrb.org"));
        assert!(!is_retry_host("rx.qvzr.org"));
        assert!(!is_retry_host("rx.comizy.io"));
    }
}
