#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Months, TimeDelta};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

const BASE: &str = "https://mangablackcat.com";
const SOURCE_ID: i64 = 2_248_402_620_929_558_947;
const TYPE_GENRES: &[&str] = &["manga", "manhwa", "manhua"];

const SEARCH_TYPES: &[(&str, Option<&str>)] = &[
    ("ทั้งหมด", None),
    ("ชื่อเรื่อง", Some("title")),
    ("ผู้แต่ง", Some("author")),
    ("แท็ก", Some("tag")),
];

const SEARCH_SORTS: &[(&str, Option<&str>)] = &[
    ("เกี่ยวข้อง", None),
    ("ใหม่สุด", Some("newest")),
    ("ยอดนิยม", Some("popular")),
];

const BROWSE_SORTS: &[(&str, &str)] = &[
    ("ยอดนิยม", "popular"),
    ("อัพเดทล่าสุด", "latest"),
    ("คะแนนสูงสุด", "rating"),
    ("A-Z", "a-z"),
];

const STATUS_OPTIONS: &[(&str, Option<&str>)] = &[
    ("ทั้งหมด", None),
    ("กำลังอัพเดท", Some("ongoing")),
    ("จบแล้ว", Some("completed")),
];

type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

#[derive(Deserialize)]
struct ComicSeriesDto {
    author: Option<AuthorDto>,
}

#[derive(Deserialize)]
struct AuthorDto {
    name: String,
}

#[derive(Deserialize)]
struct RatingSnapshotDto {
    data: RatingDataDto,
}

#[derive(Deserialize)]
struct RatingDataDto {
    average: f64,
    count: i32,
}

#[derive(Clone, Deserialize)]
struct GenreDto {
    id: String,
    name: String,
}

pub struct MangaBlackCat {
    info: SourceInfo,
    net: Net,
    now: Clock,
    genres: Mutex<Option<Vec<GenreDto>>>,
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

fn format_rating(score: f64, votes: i32) -> String {
    let clamped = score.clamp(0.0, 5.0);
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Preserve the upstream numeric rounding and conversion rules"
    )]
    let filled = clamped.round() as usize;
    let empty = 5usize.saturating_sub(filled);
    let stars = format!("{}{}", "★".repeat(filled), "☆".repeat(empty));
    let rounded = (clamped * 100.0).round() / 100.0;
    let num = if (rounded - rounded.trunc()).abs() < 1e-9 {
        format!("{rounded:.0}")
    } else if ((rounded * 10.0) - (rounded * 10.0).trunc()).abs() < 1e-9 {
        format!("{rounded:.1}")
    } else {
        format!("{rounded:.2}")
    };
    format!("{stars} {num} ({votes})")
}

fn aside_value(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let dt_sel = css("aside dl dt")?;
    for dt in doc.select(&dt_sel) {
        if text(dt) == label {
            let next = dt
                .next_siblings()
                .find_map(ElementRef::wrap)
                .map(text)
                .filter(|v| !v.is_empty());
            return Ok(next);
        }
    }
    Ok(None)
}

fn parse_relative_date(raw: &str, now: i64) -> i64 {
    static RE: LazyLock<Option<regex::Regex>> =
        LazyLock::new(|| regex::Regex::new(r"(\d+)\s*([a-z]+)\s+ago").ok());
    let Some(caps) = RE.as_ref().and_then(|re| re.captures(raw)) else {
        return 0;
    };
    let Ok(n) = caps[1].parse::<i64>() else {
        return 0;
    };
    let Some(time) = DateTime::from_timestamp_millis(now) else {
        return 0;
    };
    let shifted = match &caps[2] {
        "s" => TimeDelta::try_seconds(n).map(|d| time - d),
        "m" => TimeDelta::try_minutes(n).map(|d| time - d),
        "h" => TimeDelta::try_hours(n).map(|d| time - d),
        "d" => TimeDelta::try_days(n).map(|d| time - d),
        "w" => TimeDelta::try_weeks(n).map(|d| time - d),
        "mo" | "mos" => u32::try_from(n)
            .ok()
            .and_then(|m| time.checked_sub_months(Months::new(m))),
        "yr" | "yrs" => u32::try_from(n)
            .ok()
            .and_then(|y| y.checked_mul(12))
            .and_then(|m| time.checked_sub_months(Months::new(m))),
        _ => None,
    };
    shifted.map_or(0, |dt| dt.timestamp_millis())
}

fn parse_manga_card(row: ElementRef<'_>, base: &Url) -> Result<Option<SManga>, SourceError> {
    let Some(image) = row.select(&css("img")?).next() else {
        return Ok(None);
    };
    let Some(link) = row.select(&css("a[href]")?).next() else {
        return Ok(None);
    };
    let title = image
        .attr("alt")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let genre = row.select(&css("p")?).next().map(text).and_then(|t| {
        let first = t.split('·').next()?.trim().to_owned();
        (!first.is_empty()).then_some(first)
    });
    Ok(Some(SManga {
        url: path_of(base, link),
        title,
        thumbnail_url: Some(abs(base, image, "src")),
        genre,
        ..SManga::default()
    }))
}

fn parse_details(doc: &Html, base: &Url, manga: &mut SManga) -> Result<(), SourceError> {
    let json_ld = doc
        .select(&css("script[type='application/ld+json']")?)
        .map(|s| s.text().collect::<String>())
        .find(|raw| raw.contains("\"ComicSeries\""))
        .and_then(|raw| serde_json::from_str::<ComicSeriesDto>(&raw).ok());

    let rating = doc
        .select(&css("[wire\\:snapshot*='rating-stars']")?)
        .next()
        .and_then(|el| el.attr("wire:snapshot"))
        .and_then(|raw| serde_json::from_str::<RatingSnapshotDto>(raw).ok())
        .map(|snap| snap.data)
        .filter(|data| data.count > 0);

    if let Some(h1) = doc.select(&css("article h1")?).next() {
        manga.title = Some(text(h1));
    }
    manga.thumbnail_url = doc
        .select(&css("article figure img")?)
        .next()
        .map(|img| abs(base, img, "src"));
    manga.author = json_ld
        .and_then(|ld| ld.author)
        .map(|a| a.name)
        .filter(|name| name != "Unknown");
    manga.status = match aside_value(doc, "สถานะ")?.as_deref() {
        Some("กำลังอัพเดท") => 1,
        Some("จบแล้ว") => 2,
        _ => 0,
    };

    let mut md = MarkdownDescription::default();
    if let Some(r) = rating {
        manga.rating = ext_common::metadata::rating_from_scale(r.average, 5.0, Some(r.count));
        md.info(&format_rating(r.average, r.count));
    }
    if let Some(desc_el) = doc
        .select(&css(
            "article [x-data*='expanded'] > [class*='leading-relaxed']",
        )?)
        .next()
    {
        md.description_html(&desc_el.inner_html(), base.as_str(), false);
    }
    md.separator();
    let views = aside_value(doc, "ยอดวิว")?;
    manga.stats.views = views.as_deref().and_then(parse_count);
    md.field("ยอดวิว", views.as_deref());
    manga.description = md.build();

    let mut genre_els: Vec<(bool, String)> = doc
        .select(&css("aside a[href*='/genre/']")?)
        .map(|a| {
            let href = abs(base, a, "href");
            let is_type = Url::parse(&href)
                .ok()
                .and_then(|u| u.path_segments()?.next_back().map(str::to_owned))
                .is_some_and(|seg| TYPE_GENRES.contains(&seg.as_str()));
            (is_type, text(a))
        })
        .collect();
    genre_els.sort_by_key(|(is_type, _)| !*is_type);
    let genres: Vec<String> = genre_els.into_iter().map(|(_, g)| g).collect();
    manga.genre = (!genres.is_empty()).then(|| genres.join(", "));
    manga.genres = genres;
    manga.initialized = true;
    Ok(())
}

fn parse_chapters(doc: &Html, base: &Url, now: i64) -> Result<Vec<SChapter>, SourceError> {
    let h4_sel = css("h4")?;
    let p_sel = css("p")?;
    let mut out = Vec::new();
    for card in doc.select(&css("a.chapter-card-link[data-chapter-number]")?) {
        let Some(h4) = card.select(&h4_sel).next() else {
            continue;
        };
        let chapter_number = card
            .attr("data-chapter-number")
            .and_then(|s| s.parse::<f32>().ok())
            .unwrap_or(-1.0);
        let date_upload = card
            .select(&p_sel)
            .next()
            .map_or(0, |p| parse_relative_date(&text(p), now));
        out.push(SChapter {
            url: path_of(base, card),
            name: text(h4),
            number: Some(ext_common::metadata::chapter_number_string(
                card.attr("data-chapter-number")
                    .unwrap_or_default()
                    .trim()
                    .parse::<f64>()
                    .unwrap_or(f64::NAN),
            )),
            chapter_number,
            date_upload,
            ..SChapter::default()
        });
    }
    Ok(out)
}

impl MangaBlackCat {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            net,
            now,
            genres: Mutex::new(None),
            info: SourceInfo {
                id: SOURCE_ID,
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

    async fn fetch_html(&self, request: Request) -> Result<(String, Url), SourceError> {
        let r = self.net.send(request).await?.success()?;
        let base = Url::parse(&r.url).map_err(|e| SourceError::Other(e.to_string()))?;
        Ok((r.text(), base))
    }

    async fn parse_manga_list(&self, url: Url) -> Result<MangasPage, SourceError> {
        let (html, base) = self.fetch_html(Request::get(url.as_str())).await?;
        let doc = Html::parse_document(&html);
        let mut mangas = Vec::new();
        for row in doc.select(&css("article.manga-card")?) {
            if let Some(m) = parse_manga_card(row, &base)? {
                mangas.push(m);
            }
        }
        let has_next_page = doc.select(&css("a[rel=next]")?).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn fetch_remaining_chapters(
        &self,
        first_base: &Url,
        last_page: i32,
        now: i64,
        mut all: Vec<SChapter>,
    ) -> Result<Vec<SChapter>, SourceError> {
        for page in 2..=last_page {
            let mut next_url = first_base.clone();
            next_url
                .query_pairs_mut()
                .append_pair("page", &page.to_string());
            let (html, base) = self
                .fetch_html(Request::get(next_url.as_str()).header("Referer", first_base.as_str()))
                .await?;
            let doc = Html::parse_document(&html);
            all.extend(parse_chapters(&doc, &base, now)?);
        }
        all.reverse();
        Ok(all)
    }

    fn build_search_url(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<Url, SourceError> {
        let mut url = Url::parse(BASE).map_err(|e| SourceError::Other(e.to_string()))?;
        let mut search_type: usize = 0;
        let mut search_sort: usize = 0;
        let mut browse_sort: usize = 0;
        let mut status_idx: usize = 0;
        let mut checked_genres: Vec<usize> = Vec::new();
        for f in filters {
            match (f.position, f.select_state) {
                (1, Some(index)) => search_type = usize::try_from(index).unwrap_or(0),
                (2, Some(index)) => search_sort = usize::try_from(index).unwrap_or(0),
                (5, Some(index)) => browse_sort = usize::try_from(index).unwrap_or(0),
                (6, Some(index)) => status_idx = usize::try_from(index).unwrap_or(0),
                _ => {}
            }
            if f.position == 7
                && let Some(ch) = f.group_change.as_deref()
                && ch.check_box_state == Some(true)
                && let Ok(idx) = usize::try_from(ch.position)
            {
                checked_genres.push(idx);
            }
        }
        if query.trim().is_empty() {
            url.set_path("/manga");
            let mut qp = url.query_pairs_mut();
            if let Some((_, Some(st))) = STATUS_OPTIONS.get(status_idx) {
                qp.append_pair("status", st);
            }
            if let Ok(guard) = self.genres.lock()
                && let Some(list) = guard.as_ref()
            {
                for idx in checked_genres {
                    if let Some(g) = list.get(idx) {
                        qp.append_pair("genres[]", &g.id);
                    }
                }
            }
            if let Some((_, s)) = BROWSE_SORTS.get(browse_sort) {
                qp.append_pair("sort", s);
            }
            qp.append_pair("page", &page.to_string());
        } else {
            url.set_path("/search");
            let mut qp = url.query_pairs_mut();
            qp.append_pair("q", query);
            if let Some((_, Some(t))) = SEARCH_TYPES.get(search_type) {
                qp.append_pair("type", t);
            }
            if let Some((_, Some(s))) = SEARCH_SORTS.get(search_sort) {
                qp.append_pair("sort", s);
            }
            qp.append_pair("page", &page.to_string());
        }
        Ok(url)
    }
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
        let mut out = vec![
            Filter::Header {
                name: "ค้นหา".to_owned(),
            },
            Filter::Select {
                name: "ค้นหาตาม".to_owned(),
                values: SEARCH_TYPES.iter().map(|(n, _)| (*n).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "เรียงผลการค้นหา".to_owned(),
                values: SEARCH_SORTS.iter().map(|(n, _)| (*n).to_owned()).collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "มังงะทั้งหมด".to_owned(),
            },
            Filter::Select {
                name: "จัดเรียง".to_owned(),
                values: BROWSE_SORTS.iter().map(|(n, _)| (*n).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "สถานะ".to_owned(),
                values: STATUS_OPTIONS
                    .iter()
                    .map(|(n, _)| (*n).to_owned())
                    .collect(),
                default: 0,
            },
        ];
        if let Ok(guard) = self.genres.lock()
            && let Some(list) = guard.as_ref()
        {
            out.push(Filter::Group {
                name: "หมวดหมู่".to_owned(),
                filters: list
                    .iter()
                    .map(|g| Filter::CheckBox {
                        name: g.name.clone(),
                        default: false,
                    })
                    .collect(),
            });
        } else {
            out.push(Filter::Separator {
                name: String::new(),
            });
            out.push(Filter::Header {
                name: "Tap 'Reset' to load filters".to_owned(),
            });
        }
        Ok(out)
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url =
            Url::parse(&format!("{BASE}/manga")).map_err(|e| SourceError::Other(e.to_string()))?;
        url.query_pairs_mut()
            .append_pair("sort", "popular")
            .append_pair("page", &page.to_string());
        self.parse_manga_list(url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url =
            Url::parse(&format!("{BASE}/latest")).map_err(|e| SourceError::Other(e.to_string()))?;
        url.query_pairs_mut().append_pair("page", &page.to_string());
        self.parse_manga_list(url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = self.build_search_url(page, query, filters)?;
        self.parse_manga_list(url).await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (html, base) = self
            .fetch_html(Request::get(format!("{BASE}{}", manga.url)))
            .await?;
        let first_batch = {
            let doc = Html::parse_document(&html);
            parse_details(&doc, &base, &mut manga)?;
            if fetch_chapters {
                let mut last_page: i32 = 1;
                for a in doc.select(&css("a[href*='page=']")?) {
                    let href = abs(&base, a, "href");
                    if let Ok(u) = Url::parse(&href)
                        && u.path() == base.path()
                        && let Some(p) = u
                            .query_pairs()
                            .find(|(k, _)| k == "page")
                            .and_then(|(_, v)| v.parse::<i32>().ok())
                    {
                        last_page = last_page.max(p);
                    }
                }
                let now = (self.now)();
                Some((last_page, now, parse_chapters(&doc, &base, now)?))
            } else {
                None
            }
        };
        let chapters = if let Some((last_page, now, all)) = first_batch {
            self.fetch_remaining_chapters(&base, last_page, now, all)
                .await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (html, base) = self
            .fetch_html(Request::get(format!("{BASE}{}", chapter.url)))
            .await?;
        let doc = Html::parse_document(&html);
        let chapter_url = base.to_string();
        Ok(doc
            .select(&css(".reader-protected img[src]")?)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: chapter_url.clone(),
                image_url: Some(abs(&base, img, "src")),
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
        let fetched = self
            .net
            .send(Request::get(self.image_url(page).await?).header("Referer", &page.url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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

fn parse_count(text: &str) -> Option<i64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let raw = &text[start..];
    let end = raw
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, ',' | '.'))
        .unwrap_or(raw.len());
    let (digits, suffix) = raw.split_at(end);
    let suffix = suffix
        .trim_start()
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .next()?;
    let scale = match suffix.to_ascii_uppercase().as_str() {
        "K" => 1000.0,
        "M" => 1_000_000.0,
        "B" => 1_000_000_000.0,
        _ => return digits.replace([',', '.'], "").parse().ok(),
    };
    let value = digits.replace(',', ".").parse::<f64>().ok()? * scale;
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "Round a scaled site count to the nearest integer"
    )]
    Some(value.round() as i64)
}
