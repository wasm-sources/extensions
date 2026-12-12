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

const BASE: &str = "https://mangablackcat.com";
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
pub struct MangaBlackCat {
    info: SourceInfo,
    net: Net,
    now: Clock,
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

fn abs(base: &Url, el: ElementRef<'_>, key: &str) -> String {
    el.attr(key)
        .filter(|s| !s.is_empty())
        .and_then(|s| base.join(s).ok())
        .map_or_default(Into::into)
}

impl MangaBlackCat {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            net,
            now,
            info: SourceInfo {
                id: 2_248_402_620_929_558_947,
                name: "MangaBlackCat".into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MangaBlackCat ({})", lang.to_uppercase()),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }

    async fn doc(&self, request: Request) -> Result<(Html, Url), SourceError> {
        let r = self.net.send(request).await?.success()?;
        Ok((
            Html::parse_document(&r.text()),
            Url::parse(&r.url).map_err(|e| SourceError::Other(e.to_string()))?,
        ))
    }
    async fn list(&self, path: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.doc(Request::get(format!("{BASE}{path}"))).await?;
        let link = css("a[href*='/manga/']")?;
        let img = css("img")?;
        let heading = css("h3")?;
        let mangas = doc
            .select(&css("article.manga-card")?)
            .filter_map(|row| {
                let a = row.select(&link).next()?;
                let cover = row.select(&img).next();
                let title = cover
                    .and_then(|el| el.attr("alt"))
                    .filter(|alt| !alt.trim().is_empty())
                    .map(str::to_owned)
                    .or_else(|| row.select(&heading).next().map(text))
                    .unwrap_or_else(|| a.attr("title").unwrap_or_default().to_owned());
                Some(SManga {
                    url: path_of(&base, a),
                    title: Some(title.trim().into()),
                    thumbnail_url: cover.map(|el| image(&base, el)),
                    ..SManga::default()
                })
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: doc
                .select(&css("a[rel=next], a[aria-label*='Next' i]")?)
                .next()
                .is_some(),
        })
    }
}
fn path_of(base: &Url, el: ElementRef<'_>) -> String {
    el.attr("href")
        .and_then(|s| base.join(s).ok())
        .map_or_default(|u| {
            let encoded = u
                .path()
                .replace('+', "%2B")
                .replace('&', "%26")
                .replace('=', "%3D");
            let mut path = url::form_urlencoded::parse(encoded.as_bytes())
                .next()
                .map_or_default(|(path, _)| path.into_owned());
            path.push_str(&u[url::Position::AfterPath..]);
            path
        })
}

use chrono::{DateTime, Months, NaiveDate, TimeDelta};
use std::collections::HashSet;
fn image(base: &Url, img: ElementRef<'_>) -> String {
    ["data-lazy-src", "data-src", "data-cfsrc", "src"]
        .into_iter()
        .find(|k| img.attr(k).is_some())
        .map_or_default(|k| abs(base, img, k))
}
fn date(raw: &str, now: i64) -> Option<i64> {
    let s = raw.trim().to_lowercase();
    if let Some(relative) = s.strip_suffix("ago") {
        let value = relative
            .trim_end()
            .trim_start_matches(|c: char| !c.is_ascii_digit());
        let (n, unit) = value.split_at(value.find(|c: char| !c.is_ascii_digit())?);
        let n = n.parse::<i64>().ok()?;
        let time = DateTime::from_timestamp_millis(now)?;
        let delta = match unit.trim() {
            "s" | "sec" | "secs" | "second" | "seconds" => TimeDelta::try_seconds(n),
            "m" | "min" | "mins" | "minute" | "minutes" => TimeDelta::try_minutes(n),
            "h" | "hr" | "hrs" | "hour" | "hours" => TimeDelta::try_hours(n),
            "d" | "day" | "days" => TimeDelta::try_days(n),
            "w" | "wk" | "wks" | "week" | "weeks" => TimeDelta::try_weeks(n),
            unit => {
                let months = match unit {
                    "mo" | "mos" | "month" | "months" => n,
                    "y" | "yr" | "yrs" | "year" | "years" => n.checked_mul(12)?,
                    _ => return None,
                };
                return Some(
                    time.checked_sub_months(Months::new(months.try_into().ok()?))?
                        .timestamp_millis(),
                );
            }
        }?;
        return Some(time.checked_sub_signed(delta)?.timestamp_millis());
    }
    let (month, rest) = s.split_once(' ')?;
    let (day, year) = rest.split_once(", ")?;
    let m = [
        "มกราคม",
        "กุมภาพันธ์",
        "มีนาคม",
        "เมษายน",
        "พฤษภาคม",
        "มิถุนายน",
        "กรกฎาคม",
        "สิงหาคม",
        "กันยายน",
        "ตุลาคม",
        "พฤศจิกายน",
        "ธันวาคม",
    ]
    .iter()
    .position(|&v| v == month)?
        + 1;
    Some(
        NaiveDate::from_ymd_opt(year.parse().ok()?, m.try_into().ok()?, day.parse().ok()?)?
            .and_hms_opt(0, 0, 0)?
            .and_utc()
            .checked_sub_signed(TimeDelta::hours(7))?
            .timestamp_millis(),
    )
}
fn details(doc: &Html, base: &Url, manga: &mut SManga) -> Result<(), SourceError> {
    manga.title = Some(
        doc.select(&css("article h1, main h1")?)
            .next()
            .map_or_default(text),
    );
    manga.thumbnail_url = doc
        .select(&css("article figure img, main figure img")?)
        .next()
        .map(|img| image(base, img));
    manga.author = doc
        .select(&css(
            "article span span.text-base-content, main span span.text-base-content",
        )?)
        .next()
        .map(text)
        .filter(|s| !s.is_empty());
    manga.status = doc
        .select(&css("article span, main span")?)
        .map(text)
        .find_map(|s| {
            if s.contains("กำลังอัพเดท") {
                Some(1)
            } else if s.contains("จบแล้ว") {
                Some(2)
            } else {
                None
            }
        })
        .unwrap_or_default();
    manga.description = Some(
        doc.select(&css(
            "article [class*=leading-relaxed], main [class*=leading-relaxed]",
        )?)
        .map(text)
        .find(|s| s.encode_utf16().count() > 80)
        .unwrap_or_default(),
    );
    manga.initialized = true;
    Ok(())
}
fn parse(doc: &Html, base: &Url, now: i64) -> Result<(Vec<SChapter>, Option<String>), SourceError> {
    let heading = css("h4")?;
    let p = css("p")?;
    let mut chapters: Vec<_> = doc
        .select(&css("a.chapter-card-link[data-chapter-number]")?)
        .map(|a| {
            let url = path_of(base, a);
            let num = a
                .attr("data-chapter-number")
                .and_then(|v| v.parse::<f32>().ok());
            let name = a
                .select(&heading)
                .next()
                .map(text)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("ตอนที่ {}", num.map_or_default(|v| v.to_string())));
            let chapter_number = num
                .or_else(|| url.trim_end_matches('/').rsplit('/').next()?.parse().ok())
                .unwrap_or(-1.);
            SChapter {
                url,
                name,
                chapter_number,
                date_upload: a
                    .select(&p)
                    .next()
                    .and_then(|el| date(&text(el), now))
                    .unwrap_or_default(),
                ..SChapter::default()
            }
        })
        .collect();
    let prefix = format!("{}/", base.path().trim_end_matches('/'));
    if chapters.is_empty() && prefix.starts_with("/manga/") && prefix != "/manga/" {
        chapters = doc
            .select(&css("a[href*='/manga/']")?)
            .filter_map(|a| {
                let url = path_of(base, a);
                let num = url
                    .split('?')
                    .next()?
                    .strip_prefix(&prefix)?
                    .trim_end_matches('/');
                let chapter_number = num.parse::<f32>().ok()?;
                let name = text(a);
                if !chapter_number.is_finite()
                    || chapter_number < 0.
                    || (!name.contains("ตอน") && !name.contains(&chapter_number.to_string()))
                {
                    return None;
                }
                Some(SChapter {
                    url,
                    name,
                    chapter_number,
                    ..SChapter::default()
                })
            })
            .collect();
    }
    let next = doc
        .select(&css("nav[aria-label='Pagination Navigation'] a[rel=next]")?)
        .next()
        .map(|a| abs(base, a, "href"))
        .filter(|s| !s.is_empty());
    Ok((chapters, next))
}
fn boot(raw: &str) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Boot {
        image: String,
    }
    let raw = raw
        .trim_start()
        .strip_prefix("JSON.parse('")?
        .split_once("')")?
        .0;
    let decoded = Html::parse_fragment(&format!("<textarea>{raw}</textarea>"))
        .root_element()
        .text()
        .collect::<String>();
    let escaped = decoded.replace("\\'", "'").replace('"', "\\\"");
    let json = serde_json::from_str::<String>(&format!("\"{escaped}\"")).ok()?;
    let img = serde_json::from_str::<Boot>(&json).ok()?.image;
    (!img.trim().is_empty()).then_some(img)
}
#[async_trait]
impl Source for MangaBlackCat {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![])
    }
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(&format!("/manga?sort=popular&page={page}")).await
    }
    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(&format!("/latest?page={page}")).await
    }
    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let query = url::form_urlencoded::byte_serialize(query.trim().as_bytes())
            .collect::<String>()
            .replace('+', "%20");
        self.list(&format!("/search?q={query}&page={page}")).await
    }
    async fn manga_update(
        &self,
        mut manga: SManga,
        mut chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE}{}", manga.url);
        let mut requested = HashSet::from([url.clone()]);
        let mut request = Request::get(url);
        let mut seen = HashSet::new();
        loop {
            let (doc, base) = self.doc(request).await?;
            if requested.len() == 1 {
                details(&doc, &base, &mut manga)?;
                if !fetch_chapters {
                    break;
                }
                chapters.clear();
            }
            let (batch, next) = parse(&doc, &base, (self.now)())?;
            chapters.extend(batch.into_iter().filter(|c| seen.insert(c.url.clone())));
            let Some(next) = next.filter(|u| requested.insert(u.clone())) else {
                break;
            };
            request = Request::get(next).header("Referer", base.as_str());
        }
        if fetch_chapters {
            chapters.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
        }
        Ok(MangaUpdate { manga, chapters })
    }
    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self
            .doc(Request::get(format!("{BASE}{}", chapter.url)))
            .await?;
        let mut images = doc
            .html()
            .split("boot:")
            .skip(1)
            .filter_map(boot)
            .collect::<Vec<_>>();
        if images.is_empty() {
            images = doc
                .select(&css("main img[src], .reader-protected img[src]")?)
                .map(|img| image(&base, img))
                .filter(|url| !url.is_empty() && !url.contains("/storage/chapter-thumbnails/"))
                .collect();
        }
        let mut seen = HashSet::new();
        Ok((0..)
            .zip(images.into_iter().filter(|url| seen.insert(url.clone())))
            .map(|(index, image_url)| Page {
                index,
                url: base.to_string(),
                image_url: Some(image_url),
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
        let fetched = self
            .net
            .send(Request::get(self.image_url(page).await?).header("Referer", &page.url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _ = tx.send(100).await;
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

#[test]
fn boot_images_decode_entities_and_script_escapes() {
    assert_eq!(
        boot(r" JSON.parse('{&quot;image&quot;:&quot;https:\/\/cdn\/a\u0026b.jpg&quot;}')")
            .as_deref(),
        Some("https://cdn/a&b.jpg")
    );
    assert_eq!(boot("JSON.parse('{}')"), None);
}

#[test]
fn bangkok_midnight_and_calendar_months() {
    assert_eq!(date("มกราคม 1, 1970", 0), Some(-25_200_000));
    assert_eq!(date("1mo ago", 89 * 86_400_000), Some(58 * 86_400_000));
}
