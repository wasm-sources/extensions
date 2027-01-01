#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use url::Url;

type ProgressTx = tokio::sync::mpsc::Sender<i32>;
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.dede.city";
const SOURCE_ID: i64 = 9_145_562_989_892_633_100;

const CATEGORIES: &[(&str, &str); 5] = &[
    ("Hàn Quốc", "/category/truyen-tranh-han-quoc"),
    ("Doujinshi", "/category/doujinshi"),
    ("Nhật Bản", "/category/nhat-ban"),
    ("COSPLAY", "/cosplay"),
    ("AI", "/category/ai"),
];

const SORTS: &[(&str, &str); 2] = &[("Mới nhất", "latest"), ("Xem nhiều", "trending")];

#[derive(Deserialize)]
struct SearchResponse {
    status: bool,
    html: String,
}

fn sel(s: &str) -> Result<Selector, SourceError> {
    Selector::parse(s).map_err(|err| SourceError::Other(format!("selector {s}: {err}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.replace('\u{a0}', " ")
        .split_ascii_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    el.value()
        .attr(attr)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .and_then(|v| base.join(v).ok())
        .map_or_default(String::from)
}

fn url_without_domain(abs: &str) -> String {
    Url::parse(abs).map_or_else(
        |_| abs.to_owned(),
        |u| {
            let mut out = u.path().to_owned();
            if let Some(q) = u.query() {
                out.push('?');
                out.push_str(q);
            }
            out
        },
    )
}

fn parse_chapter_date(raw: Option<&str>) -> i64 {
    let Some(text) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(text, "%-d/%-m/%Y")
        .or_else(|_| NaiveDate::parse_from_str(text, "%d/%m/%Y"))
    else {
        return 0;
    };
    let Some(tz) = FixedOffset::east_opt(7 * 3600) else {
        return 0;
    };
    let Some(naive) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    tz.from_local_datetime(&naive)
        .single()
        .map_or(0, |dt| dt.timestamp_millis())
}

fn format_stars(score: f64) -> String {
    let clamped = score.clamp(0.0, 5.0);
    let mut stars = String::new();
    for i in 0..5u8 {
        let rem = clamped - f64::from(i);
        if rem >= 0.75 {
            stars.push('★');
        } else if rem >= 0.25 {
            stars.push('✬');
        } else {
            stars.push('☆');
        }
    }
    let num = format!("{score:.2}");
    let num = num.trim_end_matches('0').trim_end_matches('.');
    format!("{stars} {num}")
}

fn info_value(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let title_sel = sel(".if-desc-title")?;
    let info_sel = sel(".if-desc-info")?;
    for row in doc.select(&sel(".if-desc__rating")?) {
        if row
            .select(&title_sel)
            .next()
            .is_some_and(|el| jsoup_text(el) == label)
        {
            return Ok(row
                .select(&info_sel)
                .next()
                .map(jsoup_text)
                .filter(|v| !v.is_empty() && v != "N/A"));
        }
    }
    Ok(None)
}

#[expect(clippy::too_many_lines, reason = "extracts all manga detail fields")]
fn parse_details(doc: &Html, base: &Url, existing: &SManga) -> Result<SManga, SourceError> {
    let title = doc
        .select(&sel(".if-desc__title h1")?)
        .next()
        .map(jsoup_text)
        .filter(|t| !t.is_empty())
        .or_else(|| {
            sel("h1.h3-title")
                .ok()
                .and_then(|s| doc.select(&s).next())
                .map(jsoup_text)
                .filter(|t| !t.is_empty())
        })
        .or_else(|| existing.title.clone().filter(|t| !t.trim().is_empty()))
        .ok_or_else(|| SourceError::Other("Missing manga title".to_owned()))?;
    let status = match info_value(doc, "Trạng thái")?
        .as_deref()
        .map(str::to_lowercase)
        .as_deref()
    {
        Some("còn tiếp" | "đang tiến hành") => 1,
        Some("hoàn thành" | "đã hoàn thành") => 2,
        Some("tạm dừng" | "tạm ngưng") => 6,
        _ => 0,
    };
    let thumbnail_url = doc
        .select(&sel(".if-thumbnail-img img")?)
        .next()
        .map(|img| abs_url(base, img, "src"))
        .filter(|u| !u.is_empty());
    let author = info_value(doc, "Tác giả")?;
    let mut genres = Vec::new();
    for s in [
        r#".breadcumb_child a.breadcrumb-item[href*="/category/"]"#,
        ".if-desc__tag .if-desc-info a.story-info__tags-item",
    ] {
        for el in doc.select(&sel(s)?) {
            let t = jsoup_text(el);
            if !t.is_empty() && !genres.contains(&t) {
                genres.push(t);
            }
        }
    }
    let mut md = MarkdownDescription::default();
    let mut header_lines = Vec::new();
    let score = doc
        .select(&sel("#rating-score")?)
        .next()
        .map(jsoup_text)
        .and_then(|t| t.parse::<f64>().ok())
        .filter(|v| *v > 0.0);
    if let Some(score) = score {
        header_lines.push(format_stars(score));
    }
    let icon_sel = sel(r#"img[src*="icon-mat2"]"#)?;
    let views_text = doc
        .select(&sel(".if-desc__interact a")?)
        .find(|a| a.select(&icon_sel).next().is_some())
        .map(jsoup_text)
        .filter(|t| !t.is_empty());
    if let Some(ref views) = views_text {
        header_lines.push(format!("Lượt xem: {views}"));
    }
    let likes_text = doc
        .select(&sel("#story-like-btn .count_liked")?)
        .next()
        .map(jsoup_text)
        .filter(|t| !t.is_empty());
    if !header_lines.is_empty() {
        md.info(&header_lines.join("\n"));
    }
    md.separator();
    let h3_sel = sel(".h3-title")?;
    let desc_sel = sel(".if-left__desc")?;
    if let Some(section) = doc
        .select(&sel(".if-left-container")?)
        .find(|c| {
            c.select(&h3_sel)
                .next()
                .is_some_and(|h| jsoup_text(h) == "Tóm tắt")
        })
        .and_then(|c| c.select(&desc_sel).next())
    {
        md.description_html(&section.inner_html(), base.as_str(), false);
    }
    Ok(SManga {
        url: existing.url.clone(),
        title: Some(title),
        thumbnail_url,
        author,
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        status,
        rating: score.and_then(|value| ext_common::metadata::rating_from_scale(value, 5.0, None)),
        description: md.build(),
        stats: ext_common::api::MangaStats {
            views: views_text.as_deref().and_then(parse_count),
            likes: likes_text.as_deref().and_then(parse_count),
            ..Default::default()
        },
        content_rating: Some(ext_common::api::ContentRating::Adults),
        initialized: true,
        memo: existing.memo.clone(),
        ..SManga::default()
    })
}

fn parse_count(text: &str) -> Option<i64> {
    let cleaned = text.trim().replace(',', "");
    if cleaned.is_empty() {
        return None;
    }
    let (num_part, multiplier) = match cleaned.chars().last()? {
        'k' | 'K' => (&cleaned[..cleaned.len() - 1], 1_000.0),
        'm' | 'M' => (&cleaned[..cleaned.len() - 1], 1_000_000.0),
        'b' | 'B' => (&cleaned[..cleaned.len() - 1], 1_000_000_000.0),
        _ => (cleaned.as_str(), 1.0),
    };
    let parsed = num_part.trim().parse::<f64>().ok()?;
    if !parsed.is_finite() {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "counts fit in i64"
    )]
    Some((parsed * multiplier).round() as i64)
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = sel("a.story-chapter__link")?;
    let mut out = Vec::new();
    for item in doc.select(&sel(".story-chapter__item")?) {
        let Some(link) = item.select(&link_sel).next() else {
            continue;
        };
        let date = item
            .children()
            .filter_map(ElementRef::wrap)
            .filter(|el| el.value().name() == "span")
            .last()
            .map(jsoup_text);
        let href = abs_url(base, link, "href");
        let name = link.value().attr("title").unwrap_or("").trim().to_owned();
        out.push(SChapter {
            url: url_without_domain(&href),
            name,
            date_upload: parse_chapter_date(date.as_deref()),
            ..SChapter::default()
        });
    }
    Ok(out)
}

pub struct DeDe {
    info: SourceInfo,
    net: Net,
}

impl DeDe {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "DeDe".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("DeDe ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let resp = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&resp.url).map_err(|err| SourceError::Other(err.to_string()))?;
        Ok((Html::parse_document(&resp.text()), base))
    }

    async fn listing(
        &self,
        page: i32,
        kind: &str,
        category_path: &str,
    ) -> Result<MangasPage, SourceError> {
        let mut u = Url::parse(&format!("{BASE_URL}{category_path}"))
            .map_err(|err| SourceError::Other(err.to_string()))?;
        u.query_pairs_mut()
            .append_pair("type", kind)
            .append_pair("page", &page.to_string());
        let (doc, base) = self.get_doc(u.as_str()).await?;
        let title_sel = sel("a.comic-item__title")?;
        let img_sel = sel("a.comic-item__thumb img")?;
        let mut mangas = Vec::new();
        for item in doc.select(&sel(".list-comic .comic-item")?) {
            let Some(link) = item.select(&title_sel).next() else {
                continue;
            };
            let href = abs_url(&base, link, "href");
            if !href.contains("/story/") && !href.contains("/cosplay/") {
                continue;
            }
            let title = jsoup_text(link);
            if title.is_empty() {
                continue;
            }
            let thumbnail_url = item
                .select(&img_sel)
                .next()
                .map(|img| abs_url(&base, img, "src"))
                .filter(|u| !u.is_empty());
            mangas.push(SManga {
                url: url_without_domain(&href),
                title: Some(title),
                thumbnail_url,
                ..SManga::default()
            });
        }
        let has_next_page = doc
            .select(&sel(".pagination a[rel=next][href]")?)
            .next()
            .is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn search_api(&self, query: &str) -> Result<MangasPage, SourceError> {
        let mut u = Url::parse(&format!("{BASE_URL}/api/v1/search-comic"))
            .map_err(|err| SourceError::Other(err.to_string()))?;
        u.query_pairs_mut().append_pair("q", query);
        let resp = self.net.send(Request::get(u.as_str())).await?.success()?;
        let data: SearchResponse = serde_json::from_str(&resp.text())
            .map_err(|err| SourceError::Other(format!("search json: {err}")))?;
        if !data.status {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let base = Url::parse(BASE_URL).map_err(|err| SourceError::Other(err.to_string()))?;
        let frag = Html::parse_fragment(&data.html);
        let thumb_sel = sel("a.searchBox__result-thumb")?;
        let title_sel = sel("a.searchBox__result-title")?;
        let img_sel = sel("img")?;
        let mut mangas = Vec::new();
        for item in frag.select(&sel(".searchBox__result-item")?) {
            let Some(link) = item.select(&thumb_sel).next() else {
                continue;
            };
            let href = abs_url(&base, link, "href");
            if !href.contains("/story/") && !href.contains("/cosplay/") {
                continue;
            }
            let Some(title) = item
                .select(&title_sel)
                .next()
                .and_then(|a| a.value().attr("title"))
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
            else {
                continue;
            };
            let thumbnail_url = item
                .select(&img_sel)
                .next()
                .map(|img| abs_url(&base, img, "src"))
                .filter(|u| !u.is_empty());
            mangas.push(SManga {
                url: url_without_domain(&href),
                title: Some(title),
                thumbnail_url,
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }
}

#[async_trait]
impl Source for DeDe {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(page, "trending", "/category").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(page, "latest", "/category").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            if page > 1 {
                return Ok(MangasPage {
                    mangas: Vec::new(),
                    has_next_page: false,
                });
            }
            return self.search_api(trimmed).await;
        }
        let mut cat_path = CATEGORIES[0].1;
        let mut sort_type = SORTS[0].1;
        for change in filters {
            if change.position == 0
                && let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok())
                && let Some((_, path)) = CATEGORIES.get(idx)
            {
                cat_path = path;
            } else if change.position == 1
                && let Some(idx) = change.select_state.and_then(|v| usize::try_from(v).ok())
                && let Some((_, val)) = SORTS.get(idx)
            {
                sort_type = val;
            }
        }
        self.listing(page, sort_type, cat_path).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Thể loại".to_owned(),
                values: CATEGORIES.iter().map(|(l, _)| (*l).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Sắp xếp".to_owned(),
                values: SORTS.iter().map(|(l, _)| (*l).to_owned()).collect(),
                default: 0,
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::EditTextPreference {
            key: Some("overrideBaseUrl".to_owned()),
            title: Some("Tên miền tự chọn".to_owned()),
            summary: Some(BASE_URL.to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(BASE_URL.to_owned()),
            default: Some(BASE_URL.to_owned()),
            dialog_title: Some("Tên miền tự chọn".to_owned()),
            dialog_message: Some("Bỏ trống để sử dụng giá trị mặc định".to_owned()),
            text: None,
        }])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.preferences().await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        let details = parse_details(&doc, &base, &manga)?;
        let chapters = parse_chapters(&doc, &base)?;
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
        Ok((
            manga.map(|m| format!("{BASE_URL}{}", m.url)),
            chapters
                .iter()
                .map(|c| Some(format!("{BASE_URL}{}", c.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        Ok(doc
            .select(&sel(".chapter-content img")?)
            .enumerate()
            .map(|(i, img)| {
                let ds = abs_url(&base, img, "data-src");
                let url = if ds.is_empty() {
                    abs_url(&base, img, "src")
                } else {
                    ds
                };
                Page {
                    index: i32::try_from(i).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(url),
                    music_key: None,
                }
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
        _progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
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
