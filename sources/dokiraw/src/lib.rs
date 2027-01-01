#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Months, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://dokiraw.site";
const SOURCE_ID: i64 = 3_967_449_247_820_755_680;

const GENRES: &[&str] = &[
    "All",
    "フルカラー",
    "Ecchi",
    "エロい",
    "コメディ",
    "ロマンス",
    "アクション",
    "スポーツ",
    "ファンタジー",
    "SF",
    "異世界",
    "心理的",
    "青年",
];

fn sel(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    el.attr(attr)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .and_then(|v| base.join(v).ok())
        .map_or_default(String::from)
}

fn encoded_path(raw: &str) -> String {
    Url::parse(raw).map_or_else(|_| raw.to_owned(), |u| u.path().to_owned())
}

fn parse_relative_date(date: &str, now_ms: i64) -> i64 {
    let Some(amount) = date
        .split(' ')
        .next()
        .and_then(|head| head.trim().parse::<i64>().ok())
    else {
        return 0;
    };
    let Some(now) = DateTime::<Utc>::from_timestamp_millis(now_ms) else {
        return 0;
    };
    let uploaded = if date.contains('秒') {
        Some(now - chrono::Duration::seconds(amount))
    } else if date.contains('分') {
        Some(now - chrono::Duration::minutes(amount))
    } else if date.contains("時間") {
        Some(now - chrono::Duration::hours(amount))
    } else if date.contains('日') {
        Some(now - chrono::Duration::days(amount))
    } else if date.contains("週間") {
        Some(now - chrono::Duration::weeks(amount))
    } else if date.contains('月') {
        u32::try_from(amount)
            .ok()
            .and_then(|m| now.checked_sub_months(Months::new(m)))
    } else if date.contains('年') {
        u32::try_from(amount.saturating_mul(12))
            .ok()
            .and_then(|m| now.checked_sub_months(Months::new(m)))
    } else {
        None
    };
    uploaded.map_or(0, |dt| dt.timestamp_millis())
}

fn parse_details(doc: &Html, base: &Url, url: &str) -> Result<SManga, SourceError> {
    let title_sel = sel("div[class*=manga-detail_boxInfo] h1")?;
    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let row_sel = sel("tr")?;
    let cell_sel = sel("td")?;
    let title_trimmed = title.trim();
    let alt_titles = doc
        .select(&row_sel)
        .find(|tr| jsoup_text(*tr).contains("代替名"))
        .and_then(|tr| tr.select(&cell_sel).last())
        .map(jsoup_text)
        .map_or_default(|raw| {
            let mut out = Vec::new();
            for part in raw.split(',') {
                let trimmed = part.trim();
                if !trimmed.is_empty()
                    && !trimmed.eq_ignore_ascii_case(title_trimmed)
                    && !out.iter().any(|existing: &String| existing == trimmed)
                {
                    out.push(trimmed.to_owned());
                }
            }
            out
        });
    let cover_sel = sel("img[src*=cover]")?;
    let thumbnail_url = doc
        .select(&cover_sel)
        .next()
        .map(|img| abs_url(base, img, "src"))
        .filter(|u| !u.is_empty());
    let status_sel = sel("div[class*=manga-detail_boxInfo] > div")?;
    let status_text = doc.select(&status_sel).next().map_or_default(jsoup_text);
    let status = match status_text.as_str() {
        "連載中" => 1,
        "完結" => 2,
        _ => 0,
    };
    let desc_sel = sel("div.work-break p")?;
    let mut md = MarkdownDescription::default();
    if let Some(p) = doc.select(&desc_sel).next_back() {
        md.description_html(&p.inner_html(), base.as_str(), false);
    }
    let genre_link_sel = sel("a[href*=genre]")?;
    let genres: Vec<String> = doc
        .select(&row_sel)
        .filter(|tr| jsoup_text(*tr).contains("ジャンル"))
        .flat_map(|tr| tr.select(&genre_link_sel).map(jsoup_text))
        .filter(|g| !g.is_empty())
        .collect();
    let genre_joined = genres.join(", ");
    Ok(SManga {
        url: url.to_owned(),
        title: Some(title),
        alt_titles,
        thumbnail_url,
        status,
        description: md.build(),
        genre: (!genre_joined.is_empty()).then_some(genre_joined),
        genres,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url, now_ms: i64) -> Result<Vec<SChapter>, SourceError> {
    let a_sel = sel("a")?;
    let chap_div_sel = sel("div[class*=manga-detail_chapter]")?;
    let span_sel = sel("span")?;
    let mut chapters = Vec::new();
    for link in doc.select(&a_sel) {
        if link.select(&chap_div_sel).next().is_none() {
            continue;
        }
        let mut spans = link.select(&span_sel);
        let Some(name_el) = spans.next() else {
            continue;
        };
        let Some(date_el) = spans.next() else {
            continue;
        };
        chapters.push(SChapter {
            url: encoded_path(&abs_url(base, link, "href")),
            name: jsoup_text(name_el),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: parse_relative_date(&jsoup_text(date_el), now_ms),
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

pub struct Dokiraw {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl Dokiraw {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Dokiraw".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Dokiraw ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn fetch_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn get_manga_list(
        &self,
        path: &str,
        page: i32,
        per_page: usize,
        params: &[(&str, &str)],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/{path}"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            for (k, v) in params {
                pairs.append_pair(k, v);
            }
            pairs.append_pair("page", &page.to_string());
        }
        let (doc, base) = self.fetch_document(url.as_str()).await?;
        let card_sel = sel("div[class*=manga-item_item]")?;
        let a_sel = sel("a")?;
        let h3_sel = sel("h3")?;
        let img_sel = sel("img")?;
        let mut mangas = Vec::new();
        for card in doc.select(&card_sel) {
            let Some(link) = card.select(&a_sel).next() else {
                continue;
            };
            let Some(heading) = card.select(&h3_sel).next() else {
                continue;
            };
            let thumb = card
                .select(&img_sel)
                .next()
                .map(|img| abs_url(&base, img, "data-original"))
                .filter(|u| !u.is_empty());
            mangas.push(SManga {
                url: encoded_path(&abs_url(&base, link, "href")),
                title: Some(jsoup_text(heading)),
                thumbnail_url: thumb,
                ..SManga::default()
            });
        }
        let has_next_page = mangas.len() == per_page;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }
}

#[async_trait]
impl Source for Dokiraw {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Search by Genre".to_owned(),
            },
            Filter::Select {
                name: "Genre".to_owned(),
                values: GENRES.iter().map(|s| (*s).to_owned()).collect(),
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
        Err(SourceError::Unsupported)
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_manga_list("hot", page, 36, &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_manga_list(
            "search/manga",
            page,
            20,
            &[("status", "-1"), ("sort", "15")],
        )
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut params: Vec<(&str, &str)> = Vec::new();
        if !query.trim().is_empty() {
            params.push(("keyword", query));
        }
        if let Some(idx) = filters
            .iter()
            .find(|c| c.position == 1)
            .and_then(|c| c.select_state)
            .and_then(|i| usize::try_from(i).ok())
            && idx != 0
            && let Some(&genre) = GENRES.get(idx)
        {
            params.push(("genre", genre));
        }
        self.get_manga_list("search/manga", page, 20, &params).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self
            .fetch_document(&format!("{BASE_URL}{}", manga.url))
            .await?;
        Ok(MangaUpdate {
            manga: parse_details(&doc, &base, &manga.url)?,
            chapters: parse_chapters(&doc, &base, (self.now)())?,
            related: None,
        })
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Ok(false);
        };
        if parsed.host_str() != Some("dokiraw.site") {
            return Ok(false);
        }
        let Some(mut segs) = parsed.path_segments() else {
            return Ok(false);
        };
        Ok(segs.next() == Some("manga") && segs.next().is_some_and(|s| !s.is_empty()))
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let parsed = Url::parse(url).map_err(|error| SourceError::Other(error.to_string()))?;
        if parsed.host_str() != Some("dokiraw.site") {
            return Err(SourceError::NotFound);
        }
        let Some(mut segs) = parsed.path_segments() else {
            return Err(SourceError::NotFound);
        };
        if segs.next() != Some("manga") {
            return Err(SourceError::NotFound);
        }
        let Some(slug) = segs.next().filter(|s| !s.is_empty()) else {
            return Err(SourceError::NotFound);
        };
        let path = format!("/manga/{slug}");
        let (doc, base) = self.fetch_document(&format!("{BASE_URL}{path}")).await?;
        let manga = parse_details(&doc, &base, &path)?;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|m| format!("{BASE_URL}{}", m.url));
        let chapter_urls = chapters
            .iter()
            .map(|c| Some(format!("{BASE_URL}{}", c.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self
            .fetch_document(&format!("{BASE_URL}{}", chapter.url))
            .await?;
        let img_sel = sel("div.page-chapter img")?;
        Ok(doc
            .select(&img_sel)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, img, "data-cdn")),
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _sent = tx.send(100).await;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_japanese_relative_dates() {
        let now = 1_700_000_000_000;
        assert_eq!(
            parse_relative_date("3 週間前", now),
            now - 3 * 7 * 86_400_000
        );
        assert_eq!(parse_relative_date("5 時間前", now), now - 5 * 3_600_000);
        assert_eq!(parse_relative_date("invalid", now), 0);
    }
}
