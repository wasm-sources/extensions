use std::collections::HashMap;
use std::sync::LazyLock;

use ext_common::api::{
    ChapterStats, ContentAccess, ExtraInfo, MangasPage, Page, SChapter, SManga, SourceError,
    UpdateStrategy,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::Map;
use url::Url;

static COUNT_RE: LazyLock<Regex> = LazyLock::new(|| {
    #[expect(clippy::expect_used, reason = "static regex is valid")]
    Regex::new(r"(?i)(\d[\d.,]*)\s*(?:([KMB])\b)?").expect("count regex")
});

#[derive(Deserialize)]
pub(crate) struct Manifest {
    #[serde(rename = "keyBase64")]
    key_base64: String,
    #[serde(default)]
    pages: Vec<ManifestPage>,
}

#[derive(Deserialize)]
pub(crate) struct ManifestPage {
    url: String,
}

impl Manifest {
    pub(crate) fn to_pages(&self, chapter_url: &str) -> Result<Vec<Page>, SourceError> {
        let base =
            Url::parse(chapter_url).map_err(|error| SourceError::Other(error.to_string()))?;
        let mut out = Vec::with_capacity(self.pages.len());
        for (index, page) in self.pages.iter().enumerate() {
            let mut resolved = base
                .join(&page.url)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            resolved.set_fragment(Some(&self.key_base64));
            out.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: chapter_url.to_owned(),
                image_url: Some(resolved.to_string()),
                music_key: None,
            });
        }
        Ok(out)
    }
}

pub(crate) fn sel(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

pub(crate) fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    el.attr(attr)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .and_then(|v| base.join(v).ok())
        .map_or_default(String::from)
}

pub(crate) fn path_only(raw: &str) -> String {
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

pub(crate) fn parse_mangas(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_sel = sel("article.series-card")?;
    let link_sel = sel("a.series-card__link")?;
    let title_sel = sel(".series-card__title")?;
    let img_sel = sel("img.series-card__image")?;
    let mut mangas = Vec::new();
    for card in doc.select(&card_sel) {
        let Some(link) = card.select(&link_sel).next() else {
            continue;
        };
        let Some(title) = card.select(&title_sel).next() else {
            continue;
        };
        let thumb = card
            .select(&img_sel)
            .next()
            .map(|img| abs_url(base, img, "src"))
            .filter(|u| !u.is_empty());
        mangas.push(SManga {
            url: path_only(&abs_url(base, link, "href")),
            title: Some(jsoup_text(title)),
            thumbnail_url: thumb,
            ..SManga::default()
        });
    }
    let next_sel = sel("ul.pagination a.lastpage")?;
    let has_next_page = doc
        .select(&next_sel)
        .next()
        .and_then(|a| a.attr("href"))
        .is_some_and(|href| !href.starts_with("javascript"));
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(crate) fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let fact_sel = sel("dl.manga-detail__facts > div")?;
    let term_sel = sel("dt")?;
    let value_sel = sel("dd")?;
    let mut facts = HashMap::new();
    for div in doc.select(&fact_sel) {
        if let (Some(term), Some(value)) =
            (div.select(&term_sel).next(), div.select(&value_sel).next())
        {
            facts.insert(jsoup_text(term), jsoup_text(value));
        }
    }
    let title = doc
        .select(&sel("h1.manga-detail__title")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let alt_titles = facts
        .get("Diğer adı")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(title.trim()))
        .map_or_default(|s| vec![s.to_owned()]);
    let thumbnail_url = doc
        .select(&sel("div#mangaKapakRes img")?)
        .next()
        .map(|img| abs_url(base, img, "src"))
        .filter(|u| !u.is_empty());
    let author = facts
        .get("Yazar")
        .filter(|a| a.as_str() != "--" && !a.is_empty())
        .cloned();
    let badge_span = doc
        .select(&sel("div.manga-detail__badges span")?)
        .next()
        .map_or_default(jsoup_text);
    let status = match badge_span.as_str() {
        "Devam ediyor" => 1,
        "Tamamlandı" => 2,
        _ => 0,
    };
    let original_language = doc
        .select(&sel("div.manga-detail__badges a")?)
        .next()
        .map(jsoup_text)
        .and_then(|t| comic_type_language(&t))
        .map(str::to_owned);
    let votes = doc
        .select(&sel("[data-rating-count]")?)
        .next()
        .and_then(|el| parse_count(&jsoup_text(el)))
        .and_then(|v| i32::try_from(v).ok());
    let rating = doc
        .select(&sel("[data-rating-average]")?)
        .next()
        .and_then(|el| jsoup_text(el).replace(',', ".").parse::<f64>().ok())
        .and_then(|score| rating_from_scale(score, 5.0, votes));
    let mut md = MarkdownDescription::default();
    if let Some(desc) = doc
        .select(&sel("div.manga-detail__description-copy")?)
        .next()
    {
        md.description_html(&desc.inner_html(), base.as_str(), false);
    }
    let genres: Vec<String> = doc
        .select(&sel(
            "div.manga-detail__badges a, div.manga-detail__genres a",
        )?)
        .map(jsoup_text)
        .filter(|g| !g.is_empty())
        .collect();
    let genre_joined = genres.join(", ");
    let mut extra_info = Vec::new();
    for label in ["Yıl", "Ekleyen"] {
        if let Some(value) = facts.get(label).filter(|v| !v.trim().is_empty()) {
            extra_info.push(ExtraInfo {
                label: label.to_owned(),
                value: value.clone(),
            });
        }
    }
    Ok(SManga {
        url: base.path().to_owned(),
        title: Some(title),
        alt_titles,
        thumbnail_url,
        author,
        status,
        original_language,
        rating,
        description: md.build(),
        genre: (!genre_joined.is_empty()).then_some(genre_joined),
        genres,
        extra_info,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

pub(crate) fn parse_chapters(
    doc: &Html,
    base: &Url,
    now_ms: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = sel("div.plylist-single")?;
    let link_sel = sel(".plylist-single-content > a")?;
    let span_sel = sel("span")?;
    let date_sel = sel(".manga-detail__chapter-date")?;
    let views_sel = sel(".view-movi")?;
    let mut chapters = Vec::new();
    for el in doc.select(&item_sel) {
        let Some(link) = el.select(&link_sel).next() else {
            continue;
        };
        let is_vip = el.select(&span_sel).any(|s| jsoup_text(s).contains("VIP"));
        let raw_href = link.attr("href").unwrap_or_default();
        let tail = raw_href.rsplit('/').next().unwrap_or_default();
        let parsed_num = tail
            .replace(',', ".")
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite());
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter.chapter_number is f32 (ADR-010)"
        )]
        let chapter_number = parsed_num.map_or(-1.0_f32, |v| v as f32);
        let date_text = el.select(&date_sel).next().map_or_default(jsoup_text);
        let views = el
            .select(&views_sel)
            .next()
            .and_then(|v| parse_count(&jsoup_text(v)));
        chapters.push(SChapter {
            url: path_only(&abs_url(base, link, "href")),
            name: jsoup_text(link),
            chapter_number,
            number: parsed_num.map(chapter_number_string),
            date_upload: parse_relative_date(&date_text, now_ms),
            content_access: if is_vip {
                ContentAccess::Locked
            } else {
                ContentAccess::Open
            },
            stats: ChapterStats { views, likes: None },
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn parse_relative_date(date: &str, now_ms: i64) -> i64 {
    let amount = date
        .split(' ')
        .next()
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let unit_ms: i64 = if date.contains("dakika") {
        60_000
    } else if date.contains("saat") {
        3_600_000
    } else if date.contains("gün") {
        86_400_000
    } else if date.contains("hafta") {
        7 * 86_400_000
    } else if date.contains("ay") {
        30 * 86_400_000
    } else if date.contains("yıl") {
        365 * 86_400_000
    } else {
        0
    };
    now_ms.saturating_sub(unit_ms.saturating_mul(amount))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_turkish_relative_dates() {
        let now = 1_700_000_000_000;
        assert_eq!(
            parse_relative_date("2 hafta önce", now),
            now - 14 * 86_400_000
        );
        assert_eq!(parse_relative_date("3 saat önce", now), now - 3 * 3_600_000);
    }
}
