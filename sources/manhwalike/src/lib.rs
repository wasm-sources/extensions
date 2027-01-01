mod genres;
#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use chrono::NaiveDate;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, RateLimit, Request, Response};
use genres::GENRES;
use scraper::{ElementRef, Html, Selector};
use std::sync::Arc;
use tokio::sync::mpsc::Sender;
use url::Url;

const BASE: &str = "https://manhwato.com";
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
pub struct Manhwalike {
    info: SourceInfo,
    net: Net,
    rate: RateLimit,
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
fn absolute(base: &Url, e: ElementRef<'_>, attr: &str) -> String {
    e.attr(attr)
        .filter(|s| !s.is_empty())
        .and_then(|s| base.join(s).ok())
        .map_or_default(Into::into)
}
fn path(base: &Url, e: ElementRef<'_>) -> String {
    e.attr("href")
        .and_then(|s| base.join(s).ok())
        .map_or_default(|u| u.path().to_owned())
}
fn missing() -> SourceError {
    SourceError::Other("java.lang.NullPointerException: null".into())
}
fn date(s: &str) -> i64 {
    let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") else {
        return 0;
    };
    d.and_hms_opt(0, 0, 0)
        .and_then(|v| v.and_local_timezone(chrono_tz::America::New_York).single())
        .map_or(0, |v| v.timestamp_millis())
}
impl Manhwalike {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            net,
            rate: RateLimit::default(),
            info: SourceInfo {
                id: 3_472_935_303_493_224_823,
                name: "Manhwalike".into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Manhwalike ({})", lang.to_uppercase()),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }
    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        if matches!(self.net, Net::Host(_))
            && Url::parse(&request.url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_owned))
                .as_deref()
                == Some("manhwato.com")
        {
            self.rate.wait(2, 1);
        }
        self.net.send(request).await?.success()
    }
    async fn doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let r = self.send(Request::get(url)).await?;
        let base = Url::parse(&r.url).map_err(|e| SourceError::Other(e.to_string()))?;
        Ok((Html::parse_document(&r.text()), base))
    }
    async fn list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.doc(url).await?;
        let link = css(".mt-update__title a")?;
        let img = css(".mt-update__cover img")?;
        let mangas = doc
            .select(&css(".mt-updates article.mt-update")?)
            .map(|e| {
                let a = e.select(&link).next().ok_or_else(missing)?;
                Ok(SManga {
                    url: path(&base, a),
                    title: Some(text(a)),
                    thumbnail_url: e.select(&img).next().map(|i| absolute(&base, i, "src")),
                    ..SManga::default()
                })
            })
            .collect::<Result<Vec<_>, SourceError>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&css(".mt-pager a[rel=next]")?).next().is_some(),
        })
    }
    async fn update(&self, mut manga: SManga) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.doc(format!("{BASE}{}", manga.url)).await?;
        manga.title = Some(text(
            doc.select(&css("h1.mt-dhero__title")?)
                .next()
                .ok_or_else(missing)?,
        ));
        manga.author = doc
            .select(&css("p.mt-dhero__by")?)
            .next()
            .map(text)
            .map(|s| s.strip_prefix("by").unwrap_or(&s).trim().to_owned())
            .filter(|s| !s.is_empty());
        manga.genre = Some(
            doc.select(&css("ul.mt-dhero__genres a")?)
                .map(text)
                .collect::<Vec<_>>()
                .join(", "),
        );
        manga.thumbnail_url = doc
            .select(&css("figure.mt-dhero__cover img")?)
            .next()
            .map(|e| absolute(&base, e, "src"));
        manga.status = if doc
            .select(&css(".mt-dhero__tags .mt-kind--ongoing")?)
            .next()
            .is_some()
        {
            1
        } else if doc
            .select(&css(".mt-dhero__tags .mt-kind--end")?)
            .next()
            .is_some()
        {
            2
        } else {
            0
        };
        let mut desc = Vec::new();
        if let Some(e) = doc.select(&css(".mt-synopsis .about")?).next() {
            desc.push(text(e));
        }
        if let Some(e) = doc.select(&css("p.mt-dhero__alt")?).next() {
            manga.alt_titles = vec![text(e)];
            desc.push(format!("Alternative names: {}", text(e)));
        }
        manga.initialized = true;
        manga.description = Some(desc.join("\n\n"));
        let name = css(".mt-clist__name")?;
        let time = css("time")?;
        let chapters = doc
            .select(&css("ol.mt-clist li a")?)
            .map(|a| {
                Ok(SChapter {
                    url: path(&base, a),
                    name: text(a.select(&name).next().ok_or_else(missing)?),
                    date_upload: a
                        .select(&time)
                        .next()
                        .and_then(|e| e.attr("datetime"))
                        .map_or(0, date),
                    ..SChapter::default()
                })
            })
            .collect::<Result<Vec<_>, SourceError>>()?;
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }
}
#[async_trait]
impl Source for Manhwalike {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "NOTE: Ignored if using text search!".into(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Genre".into(),
                values: GENRES.iter().map(|x| x.0.into()).collect(),
                default: 0,
            },
        ])
    }
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(format!("{BASE}/top-manga?page={page}")).await
    }
    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(format!("{BASE}/?page={page}")).await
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
            let seg: Vec<_> = url.path_segments().map_or_default(Iterator::collect);
            if url.host_str() != Some("manhwato.com")
                || seg.first() != Some(&"manhwa")
                || seg.get(1).is_none_or(|s| s.is_empty())
            {
                return Ok(MangasPage::default());
            }
            let manga = SManga {
                url: format!(
                    "/manhwa/{}",
                    *seg.get(1)
                        .ok_or_else(|| SourceError::Other("invalid seg index".to_owned()))?
                ),
                ..SManga::default()
            };
            let m = self.update(manga).await?.manga;
            return Ok(MangasPage {
                mangas: vec![m],
                has_next_page: false,
            });
        }
        let mut url = Url::parse(BASE).map_err(|e| SourceError::Other(e.to_string()))?;
        if query.is_empty() {
            let genre = filters
                .iter()
                .rev()
                .find(|f| f.position == 2)
                .and_then(|f| f.select_state)
                .and_then(|i| usize::try_from(i).ok())
                .and_then(|i| GENRES.get(i))
                .map_or("", |g| g.1);
            url.set_path(&if genre.is_empty() {
                "/top-manga".into()
            } else {
                format!("/manhwa-genre/{genre}")
            });
        } else {
            url.set_path("/search");
            url.query_pairs_mut().append_pair("q", query);
        }
        url.query_pairs_mut().append_pair("page", &page.to_string());
        self.list(url.into()).await
    }
    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.update(manga).await
    }
    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{BASE}{}", chapter.url);
        let (doc, base) = self.doc(url.clone()).await?;
        Ok(doc
            .select(&css(
                ".mt-pages figure.mt-page img, .mt-pages .page-chapter img",
            )?)
            .enumerate()
            .map(|(i, e)| Page {
                index: i32::try_from(i).unwrap_or(i32::MAX),
                url: url.clone(),
                image_url: Some(absolute(&base, e, "src")),
                music_key: None,
            })
            .collect())
    }
    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|m| format!("{BASE}{}", m.url)),
            chapters
                .iter()
                .map(|c| Some(format!("{BASE}{}", c.url)))
                .collect(),
        ))
    }
    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }
    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let response = self
            .send(Request::get(self.image_url(page).await?).header("Referer", &page.url))
            .await?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(response)
    }
    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.send(Request::get(url)).await?.into_fetched())
    }
}
#[test]
fn dates() {
    assert_eq!(date("1970-01-01"), 18_000_000);
    assert_eq!(date("invalid"), 0);
    assert_eq!(date("2024-07-01"), 1_719_806_400_000);
}
