#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaStats, MangaUpdate, MangasPage, Page, PrefValue,
    Preference, ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
    UpdateStrategy,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangabr.blog";
const SOURCE_ID: i64 = 2_253_598_980_094_211_710;

static COVER_SIZE_RE: LazyLock<Regex> = LazyLock::new(|| {
    #[expect(clippy::expect_used, reason = "static regex is valid")]
    Regex::new(r"-\d+x\d+(\.\w+)$").expect("cover size regex")
});

static COUNT_RE: LazyLock<Regex> = LazyLock::new(|| {
    #[expect(clippy::expect_used, reason = "static regex is valid")]
    Regex::new(r"(?i)(\d[\d.,]*)\s*(?:([KMB])\b)?").expect("count regex")
});

fn sel(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn own_text(el: ElementRef<'_>) -> String {
    let mut out = String::new();
    for child in el.children() {
        if let Node::Text(text) = child.value() {
            out.push_str(text);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    el.attr(attr)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .and_then(|v| base.join(v).ok())
        .map_or_default(String::from)
}

fn original_cover_url(url: &str) -> String {
    COVER_SIZE_RE.replace(url, "$1").into_owned()
}

fn url_without_domain(raw: &str) -> String {
    Url::parse(raw).map_or_else(|_| raw.to_owned(), |u| u.path().to_owned())
}

fn parse_count(raw: &str) -> Option<i64> {
    let caps = COUNT_RE.captures(raw)?;
    let number = caps.get(1)?.as_str();
    let suffix = caps.get(2).map(|m| m.as_str().to_ascii_uppercase());
    let multiplier = match suffix.as_deref() {
        Some("K") => 1_000.0,
        Some("M") => 1_000_000.0,
        Some("B") => 1_000_000_000.0,
        _ => {
            let digits: String = number.chars().filter(char::is_ascii_digit).collect();
            return digits.parse::<i64>().ok();
        }
    };
    let val = number.replace(',', ".").parse::<f64>().ok()?;
    let scaled = (val * multiplier).round();
    if !scaled.is_finite() {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "scaled count fits in i64"
    )]
    Some(scaled as i64)
}

fn parse_relative_date(date: &str, now_ms: i64) -> i64 {
    let digits: String = date.chars().filter(char::is_ascii_digit).collect();
    let amount = digits.parse::<i64>().unwrap_or(0);
    let unit_ms: i64 = if date.contains("minuto") {
        60_000
    } else if date.contains("hora") {
        3_600_000
    } else if date.contains("dia") {
        86_400_000
    } else if date.contains("semana") {
        7 * 86_400_000
    } else if date.contains("mês") || date.contains("meses") {
        30 * 86_400_000
    } else if date.contains("ano") {
        365 * 86_400_000
    } else {
        0
    };
    now_ms.saturating_sub(unit_ms.saturating_mul(amount))
}

fn parse_cards(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let card_sel = sel(".manga-card-modern, .manga-card")?;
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
            .map(|img| original_cover_url(&abs_url(base, img, "src")))
            .filter(|u| !u.is_empty());
        mangas.push(SManga {
            url: url_without_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(heading)),
            thumbnail_url: thumb,
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn parse_details(doc: &Html, base: &Url, url: &str) -> Result<SManga, SourceError> {
    let title_sel = sel("h1.manga-title")?;
    let title = doc
        .select(&title_sel)
        .next()
        .map(own_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let cover_sel = sel("img.manga-cover-image")?;
    let thumbnail_url = doc
        .select(&cover_sel)
        .next()
        .map(|img| original_cover_url(&abs_url(base, img, "src")))
        .filter(|u| !u.is_empty());
    let syn_sel = sel(".synopsis-content")?;
    let mut md = MarkdownDescription::default();
    if let Some(syn) = doc.select(&syn_sel).next() {
        md.description_html(&syn.inner_html(), base.as_str(), false);
    }
    let tag_sel = sel(".manga-tag")?;
    let genres: Vec<String> = doc
        .select(&tag_sel)
        .map(jsoup_text)
        .filter(|t| !t.is_empty() && !t.chars().all(|c| c.is_ascii_digit()))
        .collect();
    let genre_joined = genres.join(", ");
    let meta_sel = sel(".manga-meta-item")?;
    let label_sel = sel(".meta-label")?;
    let value_sel = sel(".meta-value")?;
    let status_text = doc
        .select(&meta_sel)
        .find(|item| {
            item.select(&label_sel)
                .any(|l| jsoup_text(l).contains("Status"))
        })
        .and_then(|item| item.select(&value_sel).next())
        .map(|v| jsoup_text(v).to_lowercase());
    let status = match status_text.as_deref() {
        Some("em andamento") => 1,
        Some("completo") => 2,
        Some("hiato") => 6,
        Some("cancelado") => 5,
        _ => 0,
    };
    let views_sel = sel(".manga-views")?;
    let views = doc
        .select(&views_sel)
        .next()
        .and_then(|el| parse_count(&jsoup_text(el)));
    Ok(SManga {
        url: url.to_owned(),
        title: Some(title),
        thumbnail_url,
        description: md.build(),
        genre: (!genre_joined.is_empty()).then_some(genre_joined),
        genres,
        status,
        stats: MangaStats {
            views,
            likes: None,
            followers: None,
        },
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url, now_ms: i64) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = sel(".chapters-list li.chapter-item")?;
    let link_sel = sel("a.chapter-link")?;
    let num_sel = sel(".chapter-number")?;
    let date_sel = sel(".chapter-date")?;
    let mut chapters = Vec::new();
    for item in doc.select(&item_sel) {
        let Some(link) = item.select(&link_sel).next() else {
            continue;
        };
        let Some(num) = item.select(&num_sel).next() else {
            continue;
        };
        let date_text = item.select(&date_sel).next().map_or_default(jsoup_text);
        chapters.push(SChapter {
            url: url_without_domain(&abs_url(base, link, "href")),
            name: jsoup_text(num),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: parse_relative_date(&date_text, now_ms),
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

pub struct MangaOnline {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl MangaOnline {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Manga Online".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Manga Online ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    fn list_url(page: i32, segments: &[&str]) -> Result<Url, SourceError> {
        let mut url = Url::parse(BASE_URL).map_err(|e| SourceError::Other(e.to_string()))?;
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base url".to_owned()))?;
            for seg in segments {
                path.push(seg);
            }
            if page > 1 {
                path.push("page");
                path.push(&page.to_string());
            }
            path.push("");
        }
        Ok(url)
    }

    async fn fetch_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn get_mangas_page(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.fetch_document(url.as_str()).await?;
        let mangas = parse_cards(&doc, &base)?;
        let next_sel = sel("a.next.page-numbers")?;
        let has_next_page = !mangas.is_empty() && doc.select(&next_sel).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }
}

#[async_trait]
impl Source for MangaOnline {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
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
        let url = Self::list_url(page, &["manga"])?;
        self.get_mangas_page(&url).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Self::list_url(page, &[])?;
        url.query_pairs_mut().append_pair("s", query.trim());
        self.get_mangas_page(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self
            .fetch_document(&format!("{BASE_URL}{}", manga.url))
            .await?;
        let details = parse_details(&doc, &base, &manga.url)?;
        let chapters = if fetch_chapters {
            parse_chapters(&doc, &base, (self.now)())?
        } else {
            Vec::new()
        };
        let related = parse_cards(&doc, &base)?;
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: Some(related),
        })
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Ok(false);
        };
        if parsed.host_str() != Some("mangabr.blog") {
            return Ok(false);
        }
        let Some(mut segs) = parsed.path_segments() else {
            return Ok(false);
        };
        let first = segs.next();
        let second = segs.next();
        Ok(matches!(first, Some("manga" | "capitulo")) && second.is_some_and(|s| !s.is_empty()))
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let parsed = Url::parse(url).map_err(|error| SourceError::Other(error.to_string()))?;
        if parsed.host_str() != Some("mangabr.blog") {
            return Err(SourceError::NotFound);
        }
        let (first, slug) = {
            let Some(mut segs) = parsed.path_segments() else {
                return Err(SourceError::NotFound);
            };
            let first = segs.next().map(str::to_owned);
            let slug = segs.next().filter(|s| !s.is_empty()).map(str::to_owned);
            (first, slug)
        };
        let Some(slug) = slug else {
            return Err(SourceError::NotFound);
        };
        let path = match first.as_deref() {
            Some("manga") => format!("/manga/{slug}/"),
            Some("capitulo") => {
                let response = self.net.send(Request::get(url)).await?.success()?;
                let base = Url::parse(&response.url)
                    .map_err(|error| SourceError::Other(error.to_string()))?;
                let doc = Html::parse_document(&response.text());
                let back_sel = sel("a.back-to-manga")?;
                let back = doc
                    .select(&back_sel)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing back link".to_owned()))?;
                url_without_domain(&abs_url(&base, back, "href"))
            }
            _ => return Err(SourceError::NotFound),
        };
        let stub = SManga {
            url: path,
            title: Some(String::new()),
            ..SManga::default()
        };
        let update = self.manga_update(stub, Vec::new(), true, false).await?;
        Ok(ResolvedResource::Manga {
            manga: update.manga,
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
        let img_sel = sel("img.chapter-image")?;
        Ok(doc
            .select(&img_sel)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, img, "src")),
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
    fn strips_resized_cover_dimensions() {
        assert_eq!(
            original_cover_url("https://mangabr.blog/wp-content/uploads/cover-200x300.jpg"),
            "https://mangabr.blog/wp-content/uploads/cover.jpg"
        );
    }

    #[test]
    fn parses_portuguese_relative_dates() {
        let now = 1_700_000_000_000;
        assert_eq!(
            parse_relative_date("há 2 semanas", now),
            now - 14 * 86_400_000
        );
        assert_eq!(parse_relative_date("há 3 horas", now), now - 3 * 3_600_000);
    }
}
