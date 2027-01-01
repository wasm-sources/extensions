use crate::error;
use chrono::{DateTime, Months, NaiveDate};
use ext_common::{
    Response,
    api::{ExtraInfo, MangaRating, MangaStats, SChapter, SManga, SourceError},
    markdown::MarkdownDescription,
};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Serialize;
use serde_json::json;
use std::{collections::HashSet, sync::LazyLock};
use url::Url;

#[derive(Serialize)]
pub(super) struct GenreRoute {
    pub name: String,
    pub slug: String,
    path: String,
}

pub(super) fn first<'a>(root: ElementRef<'a>, css: &str) -> Option<ElementRef<'a>> {
    root.select(&Selector::parse(css).ok()?).next()
}

fn all<'a>(root: ElementRef<'a>, css: &str) -> Vec<ElementRef<'a>> {
    Selector::parse(css).map_or_else(|_| Vec::new(), |s| root.select(&s).collect())
}

fn text(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn own(el: ElementRef<'_>) -> String {
    el.children()
        .filter_map(|node| node.value().as_text())
        .map(|t| &**t)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn names(root: ElementRef<'_>, css: &str) -> Vec<String> {
    all(root, css)
        .into_iter()
        .map(text)
        .filter(|s| !s.is_empty())
        .collect()
}

fn updating(s: &str) -> bool {
    let s = s.to_lowercase();
    s.contains("updating") || s.contains("atualizando")
}

fn thumbnail(base: &Url, el: ElementRef<'_>) -> Option<String> {
    static SIZE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"-\d+x\d+(\.\w+)$").ok());
    let src = [
        "data-src",
        "data-lazy-src",
        "data-lzl-src",
        "data-cfsrc",
        "data-manga-src",
    ]
    .iter()
    .find_map(|name| el.attr(name))
    .or_else(|| {
        el.attr("srcset")?
            .split(',')
            .filter_map(|pair| {
                let mut fields = pair.split_whitespace();
                let url = fields.next()?;
                let size = fields
                    .next()
                    .and_then(|v| v.trim_end_matches(['w', 'x']).parse::<u32>().ok())
                    .unwrap_or_default();
                Some((size, url))
            })
            .max()
            .map(|(_, url)| url)
    })
    .or_else(|| el.attr("src"))?;
    let image = base.join(src).ok()?;
    Some(SIZE.as_ref()?.replace(image.as_str(), "$1").into_owned())
}

pub(super) fn archive(response: &Response) -> Result<Vec<SManga>, SourceError> {
    let base = Url::parse(&response.url).map_err(|e| error(e.to_string()))?;
    let doc = Html::parse_document(&response.text());
    Ok(all(
        doc.root_element(),
        "div.page-item-detail, .manga__item, .c-tabs-item__content",
    )
    .into_iter()
    .filter_map(|item| {
        let id = item
            .attr("data-post-id")
            .or_else(|| first(item, "[data-post-id]")?.attr("data-post-id"))?;
        let link = first(item, ".post-title a")?;
        let url = base.join(link.attr("href")?).ok()?;
        let mut manga = SManga {
            url: id.into(),
            title: Some(text(link)),
            thumbnail_url: first(item, "img").and_then(|img| thumbnail(&base, img)),
            ..Default::default()
        };
        manga.memo.insert("path".into(), json!(url.path()));
        Some(manga)
    })
    .collect())
}

fn routes(root: ElementRef<'_>, base: &Url, filter: bool) -> Vec<GenreRoute> {
    let css = if filter {
        ".layout-list a.title"
    } else {
        "div.genres-content a"
    };
    all(root, css)
        .into_iter()
        .filter_map(|el| {
            let url = base.join(el.attr("href")?).ok()?;
            let path = url.path().to_owned();
            let (name, slug) = if filter {
                (
                    el.attr("title")?.to_owned(),
                    percent_encoding::percent_decode_str(url.path_segments()?.nth(1)?)
                        .decode_utf8_lossy()
                        .into_owned(),
                )
            } else {
                (
                    text(el),
                    path.trim_end_matches('/').rsplit('/').next()?.to_owned(),
                )
            };
            Some(GenreRoute { name, slug, path })
        })
        .collect()
}

pub(super) fn genres(response: &Response) -> Result<Vec<GenreRoute>, SourceError> {
    Ok(routes(
        Html::parse_document(&response.text()).root_element(),
        &Url::parse(&response.url).map_err(|e| error(e.to_string()))?,
        true,
    ))
}

fn manga_id(root: ElementRef<'_>) -> Option<String> {
    [
        ("[id^=manga-chapters-holder]", "data-id"),
        ("input.rating-post-id", "value"),
        ("a[data-post]", "data-post"),
        ("#manga-reading-nav-head[data-id]", "data-id"),
    ]
    .iter()
    .find_map(|(css, key)| {
        first(root, css)?
            .attr(key)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    })
    .or_else(|| {
        Url::parse(first(root, "link[rel=shortlink]")?.attr("href")?)
            .ok()?
            .query_pairs()
            .find(|(k, _)| k == "p")
            .map(|(_, v)| v.into_owned())
    })
}

pub(super) fn id(response: &Response) -> Option<String> {
    manga_id(Html::parse_document(&response.text()).root_element())
}

pub(super) fn reading(response: &Response) -> bool {
    first(
        Html::parse_document(&response.text()).root_element(),
        "body.reading-manga",
    )
    .is_some()
}

fn field<'a>(root: ElementRef<'a>, label: &str) -> Option<ElementRef<'a>> {
    all(root, ".post-content_item")
        .into_iter()
        .find_map(|item| {
            let heading = own(first(item, "h5")?);
            if (label == "Loại" && heading != label)
                || !heading.to_lowercase().contains(&label.to_lowercase())
            {
                return None;
            }
            first(item, ".summary-content")
        })
}

fn rating(root: ElementRef<'_>) -> Option<MangaRating> {
    let votes = first(root, "#countrate").and_then(|e| text(e).parse().ok());
    let value = text(first(root, "#averagerate")?).parse::<f64>().ok()?;
    if votes == Some(0) || !(0.0..=5.0).contains(&value) {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "Rating is bounded to 0 through 100"
    )]
    let score = (value * 20.0).round() as i32;
    Some(MangaRating::clamped(score, votes))
}

fn count(el: ElementRef<'_>) -> Option<i64> {
    let value = text(el).to_ascii_uppercase();
    let value = value.trim_matches(|c: char| !c.is_ascii_digit() && !matches!(c, 'K' | 'M' | 'B'));
    let factor = match value.chars().last()? {
        'K' => 1000.0,
        'M' => 1e6,
        'B' => 1e9,
        _ => return value.replace([',', '.', ' '], "").parse().ok(),
    };
    let number = value
        .trim_end_matches(['K', 'M', 'B'])
        .replace(',', ".")
        .parse::<f64>()
        .ok()?;
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "Compact counts represent whole views or followers"
    )]
    Some((number * factor).round() as i64)
}

fn grouped(value: i64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (i, c) in digits.char_indices() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn metrics(m: &SManga) -> String {
    let mut lines = Vec::new();
    if let Some(r) = &m.rating {
        let halves = usize::try_from((r.score + 5) / 10)
            .unwrap_or_default()
            .min(10);
        let stars = format!(
            "{}{}{}",
            "★".repeat(halves / 2),
            "✬".repeat(halves % 2),
            "☆".repeat(5 - halves.div_ceil(2))
        );
        let votes = r.votes.map_or_else(String::new, |n| format!(" ({n})"));
        lines.push(format!("{stars} {}{votes}", f64::from(r.score) / 10.0));
    }
    let stats = [("👁", m.stats.views), ("🔖", m.stats.followers)]
        .into_iter()
        .filter_map(|(symbol, count)| Some(format!("{symbol} {}", grouped(count?))))
        .collect::<Vec<_>>()
        .join(" · ");
    if !stats.is_empty() {
        lines.push(stats);
    }
    lines.join("\n")
}

fn description(root: ElementRef<'_>, base: &Url, m: &SManga) -> Option<String> {
    let mut builder = MarkdownDescription::default();
    if let Some(el) = first(
        root,
        "div.description-summary div.summary__content, div.summary_content div.post-content_item > h5 + div, div.summary_content div.manga-excerpt",
    ) {
        let mut paragraphs = all(el, "p");
        if paragraphs.is_empty() {
            paragraphs.push(el);
        }
        for p in paragraphs {
            builder.description_html(&p.inner_html(), base.as_str(), false);
        }
    }
    builder.alt_titles(&m.alt_titles, "Alternative Names");
    for info in &m.extra_info {
        builder.field(&info.label, Some(&info.value));
    }
    let result = [Some(metrics(m)), builder.build()]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    (!result.is_empty()).then_some(result)
}

pub(super) fn details(
    response: &Response,
    id: Option<&str>,
    preserve: Option<&str>,
) -> Result<SManga, SourceError> {
    let base = Url::parse(&response.url).map_err(|e| error(e.to_string()))?;
    let doc = Html::parse_document(&response.text());
    let root = doc.root_element();
    let title = first(
        root,
        "div.post-title h3, div.post-title h1, #manga-title > h1",
    )
    .map(own)
    .filter(|v| !v.is_empty())
    .ok_or(SourceError::NotFound)?;
    let id = id
        .map(str::to_owned)
        .or_else(|| manga_id(root))
        .ok_or(SourceError::NotFound)?;
    let legacy = preserve.filter(|s| !s.chars().all(char::is_numeric));
    let alt = first(root, ".post-content_item.alternative .summary-content")
        .or_else(|| field(root, "Tên khác"))
        .map(own)
        .filter(|s| !s.is_empty() && s != &title && !updating(s));
    let author = names(root, "div.author-content a[rel=tag]")
        .into_iter()
        .filter(|s| !updating(s))
        .collect::<Vec<_>>()
        .join(", ");
    let translator = names(root, "div.artist-content > a").join(", ");
    let state = field(root, "Tình trạng")
        .or_else(|| first(root, ".manga-status-badge"))
        .map_or(0, |el| status(&text(el)));
    let mut m = SManga {
        url: legacy.unwrap_or(&id).into(),
        title: Some(title),
        author: (!author.is_empty()).then_some(author),
        status: state,
        initialized: true,
        thumbnail_url: first(root, "div.summary_image img").and_then(|img| thumbnail(&base, img)),
        alt_titles: alt.into_iter().collect(),
        rating: rating(root),
        stats: MangaStats {
            views: first(
                root,
                ".stat-views .stat-value, .manga-rate-view-comment .item:has(.ion-ios-eye)",
            )
            .and_then(count),
            followers: first(root, ".stat-bookmarks .stat-value").and_then(count),
            likes: None,
        },
        ..Default::default()
    };
    if !translator.is_empty() {
        m.extra_info.push(ExtraInfo {
            label: "Dịch".into(),
            value: translator,
        });
    }
    m.memo.insert("path".into(), json!(base.path()));
    if legacy.is_some() {
        m.memo.insert("id".into(), json!(id));
    }
    let routes = routes(root, &base, false);
    if !routes.is_empty() {
        m.memo.insert("genres".into(), json!(routes));
    }
    let mut genres: Vec<_> = routes.into_iter().map(|g| g.name).collect();
    genres.extend(names(root, "div.tags-content a"));
    if let Some(kind) = field(root, "Type") {
        genres.push(text(kind));
    }
    if let Some(kind) = field(root, "Loại") {
        genres.extend(text(kind).split(", ").map(str::to_owned));
    }
    let mut seen = HashSet::new();
    genres.retain(|g| !g.is_empty() && seen.insert(g.to_lowercase()));
    m.genre = (!genres.is_empty()).then(|| genres.join(", "));
    m.genres = genres;
    m.description = description(root, &base, &m);
    Ok(m)
}

fn date(value: &str, now: i64) -> Option<i64> {
    if let Ok(date) = NaiveDate::parse_from_str(value, "%d/%m/%Y") {
        return Some(date.and_hms_opt(0, 0, 0)?.and_utc().timestamp_millis());
    }
    let value = value.to_lowercase();
    if value.starts_with("today") || value.starts_with("yesterday") {
        return Some(
            (now.div_euclid(86_400_000) - i64::from(value.starts_with("yesterday"))) * 86_400_000,
        );
    }
    let n = value
        .split(|c: char| !c.is_ascii_digit())
        .find(|s| !s.is_empty())?
        .parse::<u32>()
        .ok()?;
    for (unit, months) in [("năm", 12), ("year", 12), ("tháng", 1), ("month", 1)] {
        if value.contains(unit) {
            return Some(
                DateTime::from_timestamp_millis(now)?
                    .checked_sub_months(Months::new(n.checked_mul(months)?))?
                    .timestamp_millis(),
            );
        }
    }
    [
        ("tuần", 604_800),
        ("week", 604_800),
        ("ngày", 86400),
        ("day", 86400),
        ("giờ", 3600),
        ("hour", 3600),
        ("phút", 60),
        ("min", 60),
        ("giây", 1),
        ("sec", 1),
    ]
    .into_iter()
    .find_map(|(unit, seconds)| {
        value
            .contains(unit)
            .then(|| now.saturating_sub(i64::from(n).saturating_mul(seconds * 1000)))
    })
}

pub(super) fn chapters(
    response: &Response,
    path: &str,
    now: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let base = Url::parse(&response.url).map_err(|e| error(e.to_string()))?;
    let doc = Html::parse_document(&response.text());
    Ok(all(doc.root_element(), "li.wp-manga-chapter")
        .into_iter()
        .filter_map(|row| {
            let link = first(row, "a")?;
            let href = link.attr("href")?.trim();
            if href.is_empty() || href.starts_with('#') || href.starts_with("javascript:") {
                return None;
            }
            let url = base.join(href).ok()?;
            let slug = url
                .path()
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())?;
            let uploaded = first(row, "img:not(.thumb)")
                .and_then(|e| e.attr("alt"))
                .filter(|v| !v.is_empty())
                .or_else(|| {
                    first(row, "span a")?
                        .attr("title")
                        .filter(|v| !v.is_empty())
                })
                .map(str::to_owned)
                .or_else(|| first(row, "span.chapter-release-date").map(text));
            let mut chapter = SChapter {
                url: slug.into(),
                name: text(link),
                chapter_number: -1.0,
                date_upload: uploaded.and_then(|d| date(&d, now)).unwrap_or_default(),
                ..Default::default()
            };
            chapter.memo.insert("mangaPath".into(), json!(path));
            Some(chapter)
        })
        .collect())
}

const STATUSES: [(i32, &[&str]); 4] = [
    (
        2,
        &[
            "completed",
            "completo",
            "completado",
            "concluído",
            "concluido",
            "finalizado",
            "achevé",
            "terminé",
            "hoàn thành",
            "مكتملة",
            "مكتمل",
            "已完结",
            "tamamlandı",
            "đã hoàn thành",
            "завершено",
            "tamamlanan",
            "complété",
        ],
    ),
    (
        1,
        &[
            "ongoing",
            "on going",
            "updating",
            "продолжается",
            "em lançamento",
            "em andamento",
            "en cours",
            "ativo",
            "lançando",
            "đang tiến hành",
            "còn nữa",
            "devam ediyor",
            "in corso",
            "in arrivo",
            "مستمرة",
            "مستمر",
            "en curso",
            "emision",
            "curso",
            "en marcha",
            "publicandose",
            "publicándose",
            "en emision",
            "en emisión",
            "连载中",
            "đang làm",
            "em postagem",
            "devam eden",
            "em progresso",
            "atualizações semanais",
            "виходить",
            "đang ra",
        ],
    ),
    (
        6,
        &[
            "on hold",
            "hiatus",
            "pausado",
            "en espera",
            "durduruldu",
            "beklemede",
            "đang chờ",
            "متوقف",
            "en pause",
            "заморожено",
            "en attente",
            "tạm dừng",
            "tạm ngưng",
        ],
    ),
    (
        5,
        &[
            "canceled",
            "cancelled",
            "cancelado",
            "iptal edildi",
            "đã hủy",
            "ملغي",
            "abandonné",
            "заброшено",
            "annulé",
        ],
    ),
];

fn status(value: &str) -> i32 {
    let value = value.to_lowercase();
    STATUSES
        .iter()
        .find_map(|(id, options)| options.iter().any(|s| value.contains(s)).then_some(*id))
        .unwrap_or_default()
}
