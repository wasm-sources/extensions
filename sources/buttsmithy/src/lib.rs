mod text;
#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use std::sync::Arc;
use tokio::sync::mpsc::Sender;
use url::Url;

const BASE: &str = "https://incase.buttsmithy.com";
const ALFIE: &str = "https://buttsmithy.com";
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
pub struct Buttsmithy {
    info: SourceInfo,
    net: Net,
}
fn css(s: &str) -> Result<Selector, SourceError> {
    Selector::parse(s).map_err(|e| SourceError::Other(e.to_string()))
}
fn text(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
fn abs(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    el.attr(attr)
        .and_then(|v| base.join(v).ok())
        .map_or_default(Into::into)
}
fn manga(url: String, title: String, alfie: bool) -> SManga {
    SManga {
        url,
        thumbnail_url: Some(text::create_url(&title, "")),
        title: Some(title),
        author: Some("InCase".into()),
        artist: Some("InCase".into()),
        genre: Some(if alfie { "fantasy, NSFW" } else { "NSFW" }.into()),
        status: if alfie { 0 } else { 2 },
        ..SManga::default()
    }
}
fn alfie() -> SManga {
    manga(ALFIE.into(), "Alfie".into(), true)
}
fn number(name: &str) -> f64 {
    let s: String = name
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    s.trim_end_matches('.').parse().unwrap_or(f64::MAX)
}
fn original_size(url: &str) -> String {
    let Some((stem, ext)) = url.rsplit_once('.') else {
        return url.into();
    };
    let Some((prefix, size)) = stem.rsplit_once('-') else {
        return url.into();
    };
    if size.split_once('x').is_some_and(|(a, b)| {
        !a.is_empty()
            && !b.is_empty()
            && a.bytes().all(|c| c.is_ascii_digit())
            && b.bytes().all(|c| c.is_ascii_digit())
    }) {
        format!("{prefix}.{ext}")
    } else {
        url.into()
    }
}
impl Buttsmithy {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            net,
            info: SourceInfo {
                id: 5_116_114_496_934_092_518,
                name: "Buttsmithy".into(),
                lang: lang.into(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Buttsmithy ({})", lang.to_uppercase()),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }
    async fn doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let r = self
            .net
            .send(Request::get(url.to_owned()))
            .await?
            .success()?;
        let doc = Html::parse_document(&r.text());
        let mut base = Url::parse(&r.url).map_err(|e| SourceError::Other(e.to_string()))?;
        if let Some(href) = doc
            .select(&css("base[href]")?)
            .next()
            .and_then(|el| el.attr("href"))
            && let Ok(u) = base.join(href)
        {
            base = u;
        }
        Ok((doc, base))
    }
    async fn list(&self) -> Result<Vec<SManga>, SourceError> {
        let (doc, base) = self.doc(&format!("{BASE}/")).await?;
        let mut items = vec![alfie()];
        let selector = css(
            "#menu-item-331 .menu-item-type-custom a[href], #menu-item-38 .menu-item-type-custom a[href]",
        )?;
        for link in doc.select(&selector) {
            let title = text(link);
            if title.contains("Alfie") {
                continue;
            }
            let url = base
                .join(link.attr("href").unwrap_or_default())
                .map_err(|e| SourceError::Other(e.to_string()))?;
            items.push(manga(
                url[url::Position::BeforePath..].to_owned(),
                title,
                false,
            ));
        }
        Ok(items)
    }
    async fn lookup(&self, url: &Url) -> Result<Vec<SManga>, SourceError> {
        match url.host_str() {
            Some("buttsmithy.com") => Ok(vec![alfie()]),
            Some("incase.buttsmithy.com") => {
                let first = {
                    let (doc, base) = self.doc(url.as_str()).await?;
                    doc.select(&css("a.comic-nav-first")?)
                        .next()
                        .and_then(|a| base.join(a.attr("href")?).ok())
                };
                Ok(self
                    .list()
                    .await?
                    .into_iter()
                    .filter(|m| {
                        m.url == url.path() || first.as_ref().is_some_and(|u| m.url == u.path())
                    })
                    .take(1)
                    .collect())
            }
            _ => Ok(vec![]),
        }
    }
    async fn chapters(&self, url: &str) -> Result<Vec<SChapter>, SourceError> {
        if url.starts_with(ALFIE) {
            let (doc, base) = self.doc(&format!("{ALFIE}/")).await?;
            let mut chapters: Vec<_> = doc
                .select(&css("#chapter option.level-0")?)
                .map(|o| SChapter {
                    url: abs(&base, o, "value"),
                    name: text(o),
                    chapter_number: -1.,
                    ..SChapter::default()
                })
                .collect();
            chapters.sort_by(|a, b| number(&b.name).total_cmp(&number(&a.name)));
            return Ok(chapters);
        }
        let first = {
            let (doc, base) = self.doc(url).await?;
            doc.select(&css("a.comic-nav-first")?)
                .next()
                .map(|a| abs(&base, a, "href"))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| url.into())
        };
        let mut current = first;
        let mut chapters = vec![];
        loop {
            let (doc, base) = self.doc(&current).await?;
            let img = doc
                .select(&css("#comic img")?)
                .next()
                .ok_or_else(|| SourceError::Other("missing comic image".into()))?;
            chapters.push(SChapter {
                url: current,
                name: img
                    .attr("alt")
                    .ok_or_else(|| SourceError::Other("missing alt".into()))?
                    .into(),
                chapter_number: -1.,
                ..SChapter::default()
            });
            let next = doc
                .select(&css(".comic-nav-next")?)
                .next()
                .map(|a| abs(&base, a, "href"))
                .filter(|s| !s.is_empty());
            let Some(next) = next else { break };
            current = next;
        }
        chapters.reverse();
        Ok(chapters)
    }
    async fn pages(&self, url: &str) -> Result<Vec<Page>, SourceError> {
        let mut images = vec![];
        if url.starts_with(ALFIE) {
            let archive = {
                let (doc, base) = self.doc(url).await?;
                doc.select(&css(".comic-chapter a")?)
                    .next()
                    .map(|a| abs(&base, a, "href"))
                    .ok_or_else(|| SourceError::Other("missing archive".into()))?
            };
            let last = {
                let (doc, base) = self.doc(&archive).await?;
                let last = doc
                    .select(&css(".paginav-pages")?)
                    .next()
                    .and_then(|e| {
                        text(e)
                            .rsplit_once(" of ")
                            .and_then(|(_, n)| n.parse::<usize>().ok())
                    })
                    .unwrap_or(1);
                images.extend(
                    doc.select(&css(".comic-thumbnail-in-archive img")?)
                        .map(|i| original_size(&abs(&base, i, "src"))),
                );
                last
            };
            for n in 2..=last {
                let u = format!("{}/page/{n}", archive.trim_end_matches('/'));
                let (doc, base) = self.doc(&u).await?;
                images.extend(
                    doc.select(&css(".comic-thumbnail-in-archive img")?)
                        .map(|i| original_size(&abs(&base, i, "src"))),
                );
            }
            images.reverse();
        } else {
            let (doc, base) = self.doc(url).await?;
            let img = doc
                .select(&css("#comic img")?)
                .next()
                .ok_or_else(|| SourceError::Other("missing comic image".into()))?;
            images.push(abs(&base, img, "src"));
        }
        Ok((0..)
            .zip(images)
            .map(|(index, image)| Page {
                index,
                url: String::new(),
                image_url: Some(image),
                music_key: None,
            })
            .collect())
    }
}
#[async_trait]
impl Source for Buttsmithy {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }
    async fn set_preference(&self, _: usize, _: PrefValue) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![])
    }
    async fn popular(&self, _: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: self.list().await?,
            has_next_page: false,
        })
    }
    async fn latest(&self, _: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }
    async fn search(&self, _: i32, q: &str, _: &[FilterChange]) -> Result<MangasPage, SourceError> {
        let q = q.trim();
        let mangas = if let Ok(u) = Url::parse(q) {
            self.lookup(&u).await?
        } else {
            self.list()
                .await?
                .into_iter()
                .filter(|m| {
                    m.title
                        .as_deref()
                        .unwrap_or_default()
                        .to_lowercase()
                        .contains(&q.to_lowercase())
                })
                .collect()
        };
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }
    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        _: bool,
        fetch: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = if manga.url.starts_with(ALFIE) {
            manga = alfie();
            ALFIE.to_owned()
        } else {
            format!("{BASE}{}", manga.url)
        };
        let chapters = if fetch {
            self.chapters(&url).await?
        } else {
            chapters
        };
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }
    async fn page_list(&self, c: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.pages(&c.url).await
    }
    async fn urls(
        &self,
        m: Option<&SManga>,
        cs: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            m.map(|m| {
                if m.url.starts_with(ALFIE) {
                    m.url.clone()
                } else {
                    format!("{BASE}{}", m.url)
                }
            }),
            cs.iter().map(|c| Some(c.url.clone())).collect(),
        ))
    }
    async fn image_url(&self, p: &Page) -> Result<String, SourceError> {
        p.image_url.clone().ok_or(SourceError::Unsupported)
    }
    async fn fetch_image(
        &self,
        p: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let result = self.fetch_thumbnail(&self.image_url(p).await?).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(result)
    }
    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        if let Some(body) = text::cover(url) {
            return Ok(Fetched {
                content_type: "image/svg+xml".into(),
                body,
            });
        }
        Ok(self
            .net
            .send(Request::get(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }
}
#[test]
fn image_sizes_and_chapters() {
    assert_eq!(original_size("https://x/a-120x200.jpg"), "https://x/a.jpg");
    assert_eq!(
        original_size("https://x/a-test.jpg"),
        "https://x/a-test.jpg"
    );
    assert!(number("Misc") > number("Chapter 4"));
}
