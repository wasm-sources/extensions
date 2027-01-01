#[cfg(target_arch = "wasm32")]
mod wasm;
use async_trait::async_trait;
use chrono::{Datelike, Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use std::sync::Arc;
use tokio::sync::mpsc::Sender;
use url::Url;
const BASE: &str = "https://kemono.cafe";
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
pub struct KemonoCafe {
    info: SourceInfo,
    net: Net,
    now: Clock,
}
fn css(s: &str) -> Result<Selector, SourceError> {
    Selector::parse(s).map_err(|e| SourceError::Other(e.to_string()))
}
fn text(e: ElementRef<'_>) -> String {
    e.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
fn abs(base: &Url, e: ElementRef<'_>, attr: &str) -> String {
    e.attr(attr)
        .and_then(|v| base.join(v).ok())
        .map_or_default(Into::into)
}
fn missing() -> SourceError {
    SourceError::Other("missing archive data".into())
}
fn comic_url(stored: &str) -> Result<Url, SourceError> {
    let path = stored.trim_start_matches('/');
    let (sub, rest) = path.split_once('/').unwrap_or((path, ""));
    Url::parse(&format!("https://{sub}.kemono.cafe/{rest}"))
        .map_err(|e| SourceError::Other(e.to_string()))
}
fn stored(url: &Url) -> String {
    format!(
        "/{}{}",
        url.host_str()
            .unwrap_or_default()
            .strip_suffix(".kemono.cafe")
            .unwrap_or_default(),
        url.path()
    )
}
fn home(url: &Url) -> Result<Url, SourceError> {
    url.join("/").map_err(|e| SourceError::Other(e.to_string()))
}
fn to_manga(el: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let url = base
        .join(el.attr("href").ok_or_else(missing)?)
        .map_err(|e| SourceError::Other(e.to_string()))?;
    let title = text(
        el.select(&css(".menu-comic-title")?)
            .next()
            .ok_or_else(missing)?,
    );
    let author = el
        .select(&css(".menu-comic-author")?)
        .next()
        .map(text)
        .filter(|s| !s.is_empty());
    let genre = el
        .parent()
        .and_then(ElementRef::wrap)
        .and_then(|p| p.prev_siblings().find_map(ElementRef::wrap))
        .map(text)
        .filter(|s| s != "Archived");
    let adult = el.select(&css(".adult-chip")?).next().map(text);
    let genres = [genre, adult].into_iter().flatten().collect::<Vec<_>>();
    Ok(SManga {
        url: stored(&url),
        title: Some(title),
        artist: author.clone(),
        author,
        genre: if genres.is_empty() {
            None
        } else {
            Some(genres.join(", "))
        },
        thumbnail_url: el.select(&css("img")?).next().map(|i| abs(base, i, "src")),
        ..SManga::default()
    })
}
#[derive(Clone)]
struct Post {
    url: String,
    date: NaiveDate,
}
struct Chapter {
    name: String,
    posts: Vec<Post>,
}
fn archive(doc: &Html, base: &Url) -> Result<Vec<Chapter>, SourceError> {
    let mut out = vec![];
    for wrap in doc.select(&css(".comic-archive-chapter-wrap")?) {
        let name = text(
            wrap.select(&css(".comic-archive-chapter")?)
                .next()
                .ok_or_else(missing)?,
        );
        let mut posts = vec![];
        for post in wrap.select(&css(".comic-list")?) {
            let a = post
                .select(&css(".comic-archive-title a")?)
                .next()
                .ok_or_else(missing)?;
            let date = text(
                post.select(&css(".comic-archive-date")?)
                    .next()
                    .ok_or_else(missing)?,
            );
            posts.push(Post {
                url: abs(base, a, "href"),
                date: NaiveDate::parse_from_str(&date, "%b %d, %Y")
                    .map_err(|e| SourceError::Other(e.to_string()))?,
            });
        }
        if !posts.is_empty() {
            out.push(Chapter { name, posts });
        }
    }
    Ok(out)
}
fn details(doc: &Html, base: &Url, comic: &Url) -> Result<Option<SManga>, SourceError> {
    for el in doc.select(&css("nav.menu-content a.menu-comic")?) {
        let u = base
            .join(el.attr("href").unwrap_or_default())
            .map_err(|e| SourceError::Other(e.to_string()))?;
        if u.host_str() == comic.host_str() {
            let mut m = to_manga(el, base)?;
            m.description = doc
                .select(&css("meta[name=description]")?)
                .next()
                .and_then(|e| e.attr("content"))
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            m.initialized = true;
            return Ok(Some(m));
        }
    }
    Ok(None)
}
fn timestamp(date: NaiveDate) -> i64 {
    date.and_hms_opt(0, 0, 0)
        .and_then(|d| Local.from_local_datetime(&d).earliest())
        .map_or(0, |d| d.timestamp_millis())
}
fn chapters(items: &[Chapter], comic: &Url) -> Result<Vec<SChapter>, SourceError> {
    let mut result = vec![];
    for c in items {
        let first = c
            .posts
            .first()
            .ok_or_else(|| SourceError::Other("invalid posts index".to_owned()))?;
        let url = Url::parse(&first.url).map_err(|e| SourceError::Other(e.to_string()))?;
        result.push(SChapter {
            url: stored(&url),
            name: c.name.clone(),
            date_upload: timestamp(first.date),
            chapter_number: -1.,
            ..SChapter::default()
        });
    }
    if result.is_empty() {
        result.push(SChapter {
            url: stored(
                &comic
                    .join("comic/")
                    .map_err(|e| SourceError::Other(e.to_string()))?,
            ),
            name: "Chapter 1".into(),
            chapter_number: -1.,
            ..SChapter::default()
        });
    } else {
        result.sort_by_key(|c| c.date_upload);
        result.reverse();
    }
    Ok(result)
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Month(i32, u32);
impl Month {
    fn of(d: NaiveDate) -> Self {
        Self(d.year(), d.month())
    }
}
#[derive(Clone, Copy)]
struct Period {
    year: i32,
    month: Option<u32>,
}
impl Period {
    fn from(m: Month) -> Self {
        Self {
            year: m.0,
            month: Some(m.1),
        }
    }
    fn last(self) -> Month {
        Month(self.year, self.month.unwrap_or(12))
    }
    fn next(self) -> Self {
        match self.month {
            Some(m) if m < 12 => Self {
                year: self.year,
                month: Some(m + 1),
            },
            _ => Self {
                year: self.year + 1,
                month: None,
            },
        }
    }
    fn first(self) -> Month {
        Month(self.year, self.month.unwrap_or(1))
    }
}
fn listing(comic: &Url, p: Option<Period>) -> Result<String, SourceError> {
    let path = match p {
        None => String::new(),
        Some(Period {
            year,
            month: Some(m),
        }) => format!("{year}/{m:02}/"),
        Some(Period { year, month: None }) => format!("{year}/"),
    };
    let mut u = comic
        .join(&path)
        .map_err(|e| SourceError::Other(e.to_string()))?;
    u.set_query(Some("post_type=comic&orderby=date&order=asc"));
    Ok(u.into())
}
impl KemonoCafe {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            net,
            now,
            info: SourceInfo {
                id: 8_676_020_771_282_634_711,
                name: "Kemono Café".into(),
                lang: lang.into(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Kemono Café ({})", lang.to_uppercase()),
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
            .and_then(|e| e.attr("href"))
            && let Ok(u) = base.join(href)
        {
            base = u;
        }
        Ok((doc, base))
    }
    async fn list(&self) -> Result<Vec<SManga>, SourceError> {
        let comic = {
            let (doc, base) = self.doc(&format!("{BASE}/")).await?;
            doc.select(&css("section.comic_list a[href]")?)
                .map(|a| abs(&base, a, "href"))
                .find(|s| {
                    Url::parse(s)
                        .ok()
                        .and_then(|u| u.host_str().map(|h| h.ends_with(".kemono.cafe")))
                        .unwrap_or(false)
                })
                .ok_or_else(missing)?
        };
        let (doc, base) = self.doc(&comic).await?;
        doc.select(&css("nav.menu-content a.menu-comic")?)
            .map(|e| to_manga(e, &base))
            .collect()
    }
    async fn get_archive(&self, comic: &Url) -> Result<(Html, Url), SourceError> {
        let url = comic
            .join("archive/")
            .map_err(|e| SourceError::Other(e.to_string()))?;
        self.doc(url.as_str()).await
    }
    async fn lookup(&self, url: &Url) -> Result<Vec<SManga>, SourceError> {
        if !url.host_str().is_some_and(|h| h.ends_with(".kemono.cafe")) {
            return Ok(vec![]);
        }
        let comic = home(url)?;
        let (doc, base) = self.get_archive(&comic).await?;
        Ok(details(&doc, &base, &comic)?.into_iter().collect())
    }
    async fn next_month(&self, post: &str) -> Result<Option<Month>, SourceError> {
        let next = {
            let (doc, base) = self.doc(post).await?;
            doc.select(&css("a.comic-nav-next")?)
                .next()
                .map(|a| abs(&base, a, "href"))
        };
        let Some(next) = next else { return Ok(None) };
        let (doc, _) = self.doc(&next).await?;
        let date = text(doc.select(&css("span.date")?).next().ok_or_else(missing)?);
        Ok(Some(Month::of(
            NaiveDate::parse_from_str(&date, "%B %d, %Y")
                .map_err(|e| SourceError::Other(e.to_string()))?,
        )))
    }
    async fn articles(
        &self,
        url: &str,
    ) -> Result<(Vec<(String, Option<String>)>, Option<String>), SourceError> {
        let (articles, link) = {
            let (doc, base) = self.doc(url).await?;
            let mut rows = vec![];
            for article in doc.select(&css("article.type-comic")?) {
                let post = abs(
                    &base,
                    article
                        .select(&css(".entry-title a")?)
                        .next()
                        .ok_or_else(missing)?,
                    "href",
                );
                let image = article
                    .select(&css("img.wp-post-image")?)
                    .next()
                    .map(|i| abs(&base, i, "src"));
                rows.push((post, image));
            }
            let link = doc
                .select(&css("a.next.page-numbers")?)
                .next()
                .map(|a| abs(&base, a, "href"));
            (rows, link)
        };
        Ok((articles, link))
    }
    async fn pages(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = comic_url(&chapter.url)?;
        let start = url.to_string();
        let comic = home(&url)?;
        let items = {
            let (doc, base) = self.get_archive(&comic).await?;
            archive(&doc, &base)?
        };
        let own = items
            .iter()
            .find(|c| c.posts.first().is_some_and(|post| post.url == start));
        let chapterless = start
            == comic
                .join("comic/")
                .map_err(|e| SourceError::Other(e.to_string()))?
                .as_str();
        if if chapterless {
            !items.is_empty()
        } else {
            own.is_none()
        } {
            return Err(SourceError::Other(
                "Chapter not found, refresh the chapter list".into(),
            ));
        }
        let months: Vec<_> = own.map_or_else(Vec::new, |c| {
            c.posts.iter().map(|p| Month::of(p.date)).collect()
        });
        let first = chapterless
            || items
                .iter()
                .min_by_key(|c| c.posts.first().map(|post| post.date))
                .is_some_and(|c| c.posts.first().is_some_and(|post| post.url == start));
        let mut period = if first {
            None
        } else {
            months.first().copied().map(Period::from)
        };
        let mut next = Some(listing(&comic, period)?);
        let mut current = if first { Some(start.clone()) } else { None };
        let mut seen = 0;
        let mut last_post = None;
        let mut images = vec![];
        while let Some(url) = next {
            let (articles, link) = self.articles(&url).await?;
            let empty = articles.is_empty();
            for (post, image) in articles {
                last_post = Some(post.clone());
                let owner = items
                    .iter()
                    .find(|c| c.posts.iter().any(|p| p.url == post))
                    .and_then(|c| c.posts.first().map(|post| post.url.as_str()));
                if let Some(owner) = owner {
                    current = Some(owner.into());
                }
                if current.as_deref() == Some(&start) {
                    images.push(image.ok_or_else(missing)?);
                    if owner == Some(&start) {
                        seen += 1;
                    }
                } else if seen == months.len() {
                    return Ok(to_pages(images));
                }
            }
            let next_month = if seen > 0 {
                months.get(seen).copied()
            } else {
                None
            };
            next = if let Some(listed) = period {
                if current.as_deref() != Some(&start)
                    && next_month.is_some_and(|m| m > listed.last())
                {
                    period = next_month.map(Period::from);
                    Some(listing(&comic, period)?)
                } else if link.is_some() {
                    link
                } else if current.as_deref() != Some(&start) {
                    None
                } else {
                    let candidate = if empty {
                        if let Some(post) = last_post.as_deref() {
                            self.next_month(post).await?.map(Period::from)
                        } else {
                            None
                        }
                    } else {
                        Some(listed.next())
                    };
                    let now = chrono::DateTime::from_timestamp_millis((self.now)())
                        .map_or(Month(9999, 12), |d| Month(d.year(), d.month()));
                    period = candidate.filter(|p| p.first() > listed.last() && p.first() <= now);
                    period.map(|p| listing(&comic, Some(p))).transpose()?
                }
            } else {
                link
            };
        }
        Ok(to_pages(images))
    }
}
fn to_pages(images: Vec<String>) -> Vec<Page> {
    (0..)
        .zip(images)
        .map(|(index, image)| Page {
            index,
            url: String::new(),
            image_url: Some(image),
            music_key: None,
        })
        .collect()
}
#[async_trait]
impl Source for KemonoCafe {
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
        manga: SManga,
        _: Vec<SChapter>,
        _: bool,
        _: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let comic = home(&comic_url(&manga.url)?)?;
        let (doc, base) = self.get_archive(&comic).await?;
        let mut manga = details(&doc, &base, &comic)?.unwrap_or(manga);
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters: chapters(&archive(&doc, &base)?, &comic)?,
            related: None,
        })
    }
    async fn page_list(&self, c: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.pages(c).await
    }
    async fn urls(
        &self,
        m: Option<&SManga>,
        cs: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            m.map(|m| comic_url(&m.url).map(Into::into)).transpose()?,
            cs.iter()
                .map(|c| comic_url(&c.url).map(|u| Some(u.into())))
                .collect::<Result<_, _>>()?,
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
        Ok(self
            .net
            .send(Request::get(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }
}
#[test]
fn urls_and_periods() {
    let u = comic_url("/theeye/comic/test/").unwrap();
    assert_eq!(stored(&u), "/theeye/comic/test/");
    assert_eq!(Period::from(Month(2020, 12)).next().first(), Month(2021, 1));
}
