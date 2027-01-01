use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentaikai.com";
const SOURCE_ID: i64 = 8_041_889_466_081_243_774;
const TYPES: &[&str] = &[
    "All",
    "Hentais",
    "Mangás Hentai",
    "Doujinshis",
    "HQs Hentai",
    "Hentai 3D",
    "Imagens Hentai",
    "One-shots",
    "Animes Hentai",
    "Coloridos",
    "Exclusivo",
];
const TYPE_PATHS: &[&str] = &[
    "",
    "hentais",
    "mangas-hentai",
    "doujinshis",
    "hqs-hentai",
    "hentai-3d",
    "imagens-hentai",
    "one-shots",
    "animes-hentai",
    "cor/colorido",
    "exclusivo",
];

pub struct HentaiKai {
    info: SourceInfo,
    net: Net,
}

impl HentaiKai {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Hentai Kai".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Hentai Kai ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn document(&self, url: String) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn type_list(
        &self,
        url: String,
        page: i32,
        type_path: &str,
    ) -> Result<MangasPage, SourceError> {
        let document = self.document(url).await?;
        let anchor = selector("a")?;
        let box_info = selector("div.box-info-serie")?;
        let next = selector(&format!("a[href*=\"/{type_path}/page/{}/\"]", page + 1))?;
        let base = Self::base_url()?;
        let mangas = document
            .select(&anchor)
            .filter(|element| element.select(&box_info).next().is_some())
            .map(|element| listing_parse(element, &base))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: document.select(&next).next().is_some(),
        })
    }

    fn base_url() -> Result<Url, SourceError> {
        Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_image(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|error| SourceError::Other(error.to_string()))
}

fn listing_parse(element: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let href = element.attr("href").unwrap_or_default();
    let absolute = base
        .join(href)
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let url = absolute
        .path()
        .strip_prefix('/')
        .unwrap_or_default()
        .to_owned();
    let image = selector("img")?;
    let thumbnail = element.select(&image).next().map(|image| {
        let lazy = image.attr("data-lazy-src").unwrap_or_default();
        let value = if lazy.is_empty() {
            image.attr("src").unwrap_or_default()
        } else {
            lazy
        };
        value.to_owned()
    });
    let raw_title = element.attr("title").unwrap_or_default().trim();
    let raw_title = if raw_title.is_empty() {
        element
            .select(&image)
            .next()
            .and_then(|image| image.attr("alt"))
            .unwrap_or_default()
            .trim()
            .to_owned()
    } else {
        raw_title.to_owned()
    };
    if raw_title.is_empty() {
        return Err(SourceError::Other(format!(
            "java.lang.IllegalStateException: Empty title for entry: {url}"
        )));
    }
    let thumbnail_url = thumbnail
        .filter(|value| !value.starts_with("data:"))
        .filter(|value| !value.is_empty());
    Ok(SManga {
        url,
        title: Some(raw_title),
        thumbnail_url,
        ..SManga::default()
    })
}

fn type_index(filters: &[FilterChange]) -> usize {
    filters
        .iter()
        .find(|change| change.position == 1)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

#[async_trait]
impl Source for HentaiKai {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Content type".to_owned(),
            },
            Filter::Select {
                name: "Type".to_owned(),
                values: TYPES.iter().map(|value| (*value).to_owned()).collect(),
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
        let url = if page == 1 {
            format!("{BASE_URL}/mangas-hentai/")
        } else {
            format!("{BASE_URL}/mangas-hentai/page/{page}/")
        };
        self.type_list(url, page, "mangas-hentai").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = if page == 1 {
            format!("{BASE_URL}/hentais/")
        } else {
            format!("{BASE_URL}/hentais/page/{page}/")
        };
        self.type_list(url, page, "hentais").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if page > 1 {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let path = TYPE_PATHS
            .get(type_index(filters))
            .copied()
            .unwrap_or_default();
        let base = if path.is_empty() {
            BASE_URL.to_owned()
        } else {
            format!("{BASE_URL}/{path}")
        };
        let mut url = Url::parse(&base).map_err(|error| SourceError::Other(error.to_string()))?;
        if !query.trim().is_empty() {
            url.query_pairs_mut().append_pair("s", query);
        }
        let document = self.document(url.to_string()).await?;
        let anchor = selector("a")?;
        let box_info = selector("div.box-info-serie")?;
        let base_url = Self::base_url()?;
        let mangas = document
            .select(&anchor)
            .filter(|element| element.select(&box_info).next().is_some())
            .map(|element| listing_parse(element, &base_url))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let document = self.document(format!("{BASE_URL}/{}", manga.url)).await?;
        let heading = selector("h1")?;
        let raw_title = document.select(&heading).next().map_or_default(jsoup_text);
        let raw_title = raw_title.trim();
        if raw_title.is_empty() {
            return Err(SourceError::Other(format!(
                "java.lang.IllegalStateException: Empty title for {}",
                manga.url
            )));
        }
        let pages = selector("li img[data-src]")?;
        manga.title = Some(raw_title.to_owned());
        manga.thumbnail_url = document
            .select(&pages)
            .next()
            .and_then(|image| image.attr("data-src"))
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
        manga.initialized = true;
        let chapters = vec![SChapter {
            url: manga.url.clone(),
            name: "Oneshot".to_owned(),
            ..SChapter::default()
        }];
        Ok(MangaUpdate {
            manga,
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
        let document = self.document(format!("{BASE_URL}/{}", chapter.url)).await?;
        let pages = selector("li img[data-src]")?;
        let mut seen: Vec<String> = Vec::new();
        for image in document.select(&pages) {
            let lazy = image.attr("data-src").unwrap_or_default();
            let value = if lazy.is_empty() {
                image.attr("src").unwrap_or_default()
            } else {
                lazy
            };
            if value.is_empty() || value.starts_with("data:") || seen.iter().any(|url| url == value)
            {
                continue;
            }
            seen.push(value.to_owned());
        }
        Ok(seen
            .into_iter()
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
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_image(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_image(url).await
    }
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element.text().collect::<String>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_indices_map_to_paths() {
        assert_eq!(type_index(&[]), 0);
        assert_eq!(*TYPE_PATHS.get(type_index(&[])).unwrap(), "");
        let change = FilterChange {
            position: 1,
            select_state: Some(9),
            ..FilterChange::default()
        };
        assert_eq!(
            *TYPE_PATHS.get(type_index(&[change])).unwrap(),
            "cor/colorido"
        );
    }

    #[test]
    fn unknown_types_fall_back_to_the_home_page() {
        let change = FilterChange {
            position: 1,
            select_state: Some(99),
            ..FilterChange::default()
        };
        assert!(TYPE_PATHS.get(type_index(&[change])).is_none());
    }

    #[test]
    fn listings_keep_the_encoded_path() {
        let base = Url::parse(BASE_URL).expect("base url");
        let html = r#"<a href="https://hentaikai.com/hentai/1ldk-jk/" title="1LDK + JK"><div class="box-info-serie"><img src="https://hentaikai.com/a.jpg"></div></a>"#;
        let document = Html::parse_document(html);
        let anchor = selector("a").expect("selector");
        let element = document.select(&anchor).next().expect("anchor");
        let manga = listing_parse(element, &base).expect("manga");
        assert_eq!(manga.url, "hentai/1ldk-jk/");
        assert_eq!(manga.title.as_deref(), Some("1LDK + JK"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://hentaikai.com/a.jpg")
        );
    }

    #[test]
    fn data_uris_are_not_thumbnails() {
        let base = Url::parse(BASE_URL).expect("base url");
        let html = r#"<a href="/x/" title="X"><div class="box-info-serie"><img data-lazy-src="data:image/gif;base64,AAAA"></div></a>"#;
        let document = Html::parse_document(html);
        let anchor = selector("a").expect("selector");
        let element = document.select(&anchor).next().expect("anchor");
        let manga = listing_parse(element, &base).expect("manga");
        assert_eq!(manga.url, "x/");
        assert!(manga.thumbnail_url.is_none());
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
