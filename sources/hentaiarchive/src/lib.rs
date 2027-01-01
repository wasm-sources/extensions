#[cfg(target_arch = "wasm32")]
mod wasm;
use async_trait::async_trait;
use ext_common::api::{
    Filter, FilterChange, MangaUpdate, MangasPage, Page, SChapter, SManga, Source, SourceError,
    SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use std::sync::Arc;
use url::Url;
const BASE: &str = "https://www.hentai-archive.com";
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
pub struct HentaiArchive {
    info: SourceInfo,
    net: Net,
    categories: tokio::sync::OnceCell<Vec<(String, String)>>,
}
fn css(s: &str) -> Result<Selector, SourceError> {
    Selector::parse(s).map_err(|e| SourceError::Other(e.to_string()))
}
fn text(e: ElementRef<'_>) -> String {
    e.text()
        .collect::<Vec<_>>()
        .join("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
fn absolute(base: &Url, e: ElementRef<'_>, key: &str) -> String {
    e.attr(key)
        .and_then(|s| base.join(s).ok())
        .map_or_default(Into::into)
}
impl HentaiArchive {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            net,
            categories: tokio::sync::OnceCell::new(),
            info: SourceInfo {
                id: 6_052_929_656_772_429_531,
                name: "HentaiArchive".into(),
                lang: lang.into(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("HentaiArchive ({})", lang.to_uppercase()),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }
    async fn doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let r = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&r.url).map_err(|e| SourceError::Other(e.to_string()))?;
        Ok((Html::parse_document(&r.text()), base))
    }
    async fn list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.doc(url).await?;
        let link = css(".post-card__tile-title a")?;
        let img = css("img.post-card__image")?;
        let mangas = doc
            .select(&css("article.post-card")?)
            .filter_map(|e| {
                let a = e.select(&link).next()?;
                let u = base.join(a.attr("href")?).ok()?;
                Some(SManga {
                    url: u[url::Position::BeforePath..].to_owned(),
                    title: Some(text(a)),
                    thumbnail_url: e.select(&img).next().map(|i| absolute(&base, i, "src")),
                    ..SManga::default()
                })
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: doc
                .select(&css("nav[aria-label=Paginazione] a[rel=next]")?)
                .next()
                .is_some(),
        })
    }
    async fn load_categories(&self) -> Result<Vec<(String, String)>, SourceError> {
        let mut result = Vec::new();
        let mut page = 1;
        loop {
            let url = format!(
                "{BASE}/wp-json/wp/v2/categories?per_page=100&page={page}&hide_empty=true&_fields=name%2Cslug%2Clink"
            );
            let r = self.net.send(Request::get(&url)).await?.success()?;
            let batch: Vec<serde_json::Value> =
                serde_json::from_str(&r.text()).map_err(|e| SourceError::Other(e.to_string()))?;
            let n = batch.len();
            for v in batch {
                if !v
                    .pointer("/link")
                    .unwrap_or(&serde_json::Value::Null)
                    .as_str()
                    .unwrap_or_default()
                    .contains("/category/hentai-video/")
                {
                    result.push((
                        v.pointer("/name")
                            .unwrap_or(&serde_json::Value::Null)
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                        v.pointer("/slug")
                            .unwrap_or(&serde_json::Value::Null)
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                    ));
                }
            }
            if n != 100 {
                break;
            }
            page += 1;
        }
        result.sort_by_key(|v| v.0.to_lowercase());
        Ok(result)
    }
}
#[async_trait]
impl Source for HentaiArchive {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(c) = self.categories.get() {
            let mut values = vec!["Tutte".into()];
            values.extend(c.iter().map(|v| v.0.clone()));
            Ok(vec![Filter::Select {
                name: "Categoria".into(),
                values,
                default: 0,
            }])
        } else {
            let _preload = self
                .categories
                .get_or_try_init(|| self.load_categories())
                .await;
            Ok(vec![Filter::Header {
                name: "Tap 'Reset' to load filters".into(),
            }])
        }
    }
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(&format!("{BASE}/category/hentai-recenti/page/{page}/"))
            .await
    }
    async fn latest(&self, _: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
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
            let mangas = if url.host_str() == Some("www.hentai-archive.com") && url.path() != "/" {
                let (doc, base) = self.doc(url.as_str()).await?;
                if let Some(img) = doc.select(&css("ol.comic__pages img")?).next() {
                    vec![SManga {
                        url: url.path().into(),
                        title: doc.select(&css("h1.title-post")?).next().map(text),
                        thumbnail_url: Some(absolute(&base, img, "src")),
                        genre: Some(
                            doc.select(&css("p.single-post__cats a")?)
                                .map(text)
                                .collect::<Vec<_>>()
                                .join(", "),
                        ),
                        description: doc.select(&css(".synopsis__text")?).next().map(text),
                        status: 2,
                        update_strategy: UpdateStrategy::OnlyFetchOnce,
                        initialized: true,
                        ..SManga::default()
                    }]
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            };
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        if filters
            .iter()
            .any(|f| f.position == 0 && f.select_state.is_some_and(|i| i > 0))
        {
            self.categories
                .get_or_try_init(|| self.load_categories())
                .await?;
        }
        let mut url = Url::parse(&format!("{BASE}/page/{page}/"))
            .map_err(|e| SourceError::Other(e.to_string()))?;
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("s", query);
            if let Some(category) = self.categories.get().and_then(|c| {
                filters
                    .iter()
                    .find(|f| f.position == 0)
                    .and_then(|f| f.select_state)
                    .and_then(|i| usize::try_from(i).ok())
                    .and_then(|i| i.checked_sub(1))
                    .and_then(|i| c.get(i))
            }) {
                q.append_pair("category_name", &category.1);
            }
        }
        self.list(url.as_str()).await
    }
    async fn manga_update(
        &self,
        mut m: SManga,
        _: Vec<SChapter>,
        details: bool,
        _: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if details {
            m.thumbnail_url = None;
            let (doc, _) = self.doc(&format!("{BASE}{}", m.url)).await?;
            m.title = doc.select(&css("h1.title-post")?).next().map(text);
            m.genre = Some(
                doc.select(&css("p.single-post__cats a")?)
                    .map(text)
                    .collect::<Vec<_>>()
                    .join(", "),
            );
            m.description = doc.select(&css(".synopsis__text")?).next().map(text);
            m.status = 2;
            m.update_strategy = UpdateStrategy::OnlyFetchOnce;
        }
        m.initialized = true;
        let chapter = SChapter {
            url: m.url.clone(),
            name: "Chapter".into(),
            chapter_number: 1.0,
            ..SChapter::default()
        };
        Ok(MangaUpdate {
            manga: m,
            chapters: vec![chapter],
            related: None,
        })
    }
    async fn page_list(&self, c: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.doc(&format!("{BASE}{}", c.url)).await?;
        Ok(doc
            .select(&css("ol.comic__pages a[data-comic-page]")?)
            .enumerate()
            .map(|(i, e)| Page {
                index: i32::try_from(i).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(absolute(&base, e, "href")),
                music_key: None,
            })
            .collect())
    }
    async fn urls(
        &self,
        m: Option<&SManga>,
        c: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            m.map(|m| format!("{BASE}{}", m.url)),
            c.iter().map(|c| Some(format!("{BASE}{}", c.url))).collect(),
        ))
    }
    async fn set_preference(
        &self,
        _: usize,
        _: ext_common::api::PrefValue,
    ) -> Result<Vec<ext_common::api::Preference>, SourceError> {
        Ok(Vec::new())
    }
    async fn image_url(&self, p: &Page) -> Result<String, SourceError> {
        p.image_url.clone().ok_or(SourceError::Unsupported)
    }
    async fn fetch_thumbnail(&self, url: &str) -> Result<ext_common::api::Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
    async fn fetch_image(
        &self,
        p: &Page,
        progress: Option<tokio::sync::mpsc::Sender<i32>>,
    ) -> Result<ext_common::api::Fetched, SourceError> {
        let f = self.fetch_thumbnail(&self.image_url(p).await?).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(f)
    }
}

#[cfg(test)]
#[tokio::test]
async fn reset_loads_options() {
    let tape =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/hentaiarchive/it/tape");
    let source = HentaiArchive::new("it", Net::Tape(tape), Arc::new(|| 0));
    assert!(matches!(
        source.filters().await.unwrap().last(),
        Some(Filter::Header { .. })
    ));
    assert!(
        source
            .filters()
            .await
            .unwrap()
            .iter()
            .any(|f| matches!(f,Filter::Select { values, .. } if values.len()>1))
    );
}
