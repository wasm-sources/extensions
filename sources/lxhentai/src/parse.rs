use std::sync::LazyLock;

use chrono::{DateTime, TimeDelta};
use ext_common::{
    Response,
    api::{
        ChapterStats, ContentRating, ExtraInfo, MangaStats, MangaUpdate, MangasPage, SChapter,
        SManga, STATUS_COMPLETED, STATUS_ONGOING, STATUS_UNKNOWN, SourceError,
    },
    markdown::MarkdownDescription,
    metadata::comic_type_language,
};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use url::Url;

static COUNT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)(\d[\d.,]*)\s*(?:([KMB])\b)?").ok());
static UP_VOTE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#""total_up_vote":(\d+)"#).ok());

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

fn document(r: &Response) -> Result<(Html, Url), SourceError> {
    Ok((
        Html::parse_document(&r.text()),
        Url::parse(&r.url).map_err(|e| SourceError::Other(e.to_string()))?,
    ))
}

fn parse_count(raw: &str) -> Option<i64> {
    let captures = COUNT_RE.as_ref()?.captures(raw)?;
    let number = captures.get(1)?.as_str();
    let suffix = captures.get(2).map(|m| m.as_str().to_ascii_uppercase());
    let multiplier = match suffix.as_deref() {
        Some("K") => 1_000.0,
        Some("M") => 1_000_000.0,
        Some("B") => 1_000_000_000.0,
        _ => {
            let digits: String = number.chars().filter(char::is_ascii_digit).collect();
            return digits.parse::<i64>().ok();
        }
    };
    let scaled = number.replace(',', ".").parse::<f64>().ok()? * multiplier;
    if !scaled.is_finite() {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "count value is finite"
    )]
    Some(scaled.round() as i64)
}

pub(crate) fn genres(html: &str) -> Result<Vec<(String, String)>, SourceError> {
    let doc = Html::parse_document(html);
    let mut seen = std::collections::HashSet::new();
    Ok(doc
        .select(&css("label")?)
        .filter_map(|e| {
            let slug = e
                .attr("@click")?
                .strip_prefix("toggleGenre('")?
                .strip_suffix("')")?;
            let name = text(e);
            (!slug.is_empty() && !name.is_empty() && seen.insert(slug)).then(|| (name, slug.into()))
        })
        .collect())
}

fn cover(e: ElementRef<'_>, base: &Url) -> Option<String> {
    if let Some(bg) = e.attr("data-bg").filter(|s| !s.is_empty()) {
        return base.join(bg).ok().map(Into::into);
    }
    let style = e.attr("style")?;
    let re = Regex::new(r#"(?i)background-image:\s*url\(['"]?([^'")]+)"#).ok()?;
    let path = re.captures(style)?.get(1)?.as_str();
    Url::parse(path)
        .or_else(|_| base.join(&format!("/{}", path.trim_start_matches('/'))))
        .ok()
        .map(Into::into)
}

pub(crate) fn list(r: &Response) -> Result<MangasPage, SourceError> {
    let (doc, base) = document(r)?;
    let page = base
        .query_pairs()
        .find(|p| p.0 == "page")
        .and_then(|p| p.1.parse::<i32>().ok())
        .unwrap_or(1);
    let link = css("a.text-ellipsis[href^='/truyen/']")?;
    let img = css("div.cover")?;
    let mut mangas = vec![];
    for item in doc.select(&css("div.manga-vertical")?) {
        let a = item
            .select(&link)
            .next()
            .ok_or_else(|| SourceError::Other("Missing title".into()))?;
        mangas.push(SManga {
            url: a.attr("href").unwrap_or_default().into(),
            title: Some(text(a)),
            thumbnail_url: item.select(&img).next().and_then(|e| cover(e, &base)),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc
            .select(&css("a#pagination[data-page]")?)
            .filter_map(|e| e.attr("data-page")?.parse::<i32>().ok())
            .any(|n| n > page),
    })
}

fn row<'a>(doc: &'a Html, label: &str) -> Option<ElementRef<'a>> {
    doc.select(&css("div > span.font-semibold").ok()?)
        .find(|e| text(*e) == label)
        .and_then(|e| ElementRef::wrap(e.parent()?))
}

fn row_value(doc: &Html, label: &str) -> Option<String> {
    let r = row(doc, label)?;
    let container = r.children().filter_map(ElementRef::wrap).find(|el| {
        (el.value().name() == "span" && !el.value().classes().any(|c| c == "font-semibold"))
            || el.value().name() == "a"
    })?;
    let links: Vec<String> = if container.value().name() == "a" {
        vec![text(container)]
    } else {
        css("a")
            .ok()
            .map_or_default(|sel| container.select(&sel).map(text).collect())
    };
    let joined = links
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    let value = if joined.is_empty() {
        text(container)
    } else {
        joined
    };
    (!value.is_empty()).then_some(value)
}

fn values(doc: &Html, label: &str, sel: &str) -> Result<Vec<String>, SourceError> {
    let sel = css(sel)?;
    Ok(row(doc, label).map_or_default(|e| e.select(&sel).map(text).collect()))
}

fn parse_alt_titles(doc: &Html) -> Vec<String> {
    let Some(r) = row(doc, "Tên khác:") else {
        return Vec::new();
    };
    let Some(cell) = r.children().filter_map(ElementRef::wrap).find(|el| {
        el.value().name() == "span" && !el.value().classes().any(|c| c == "font-semibold")
    }) else {
        return Vec::new();
    };
    let mut fragments: Vec<String> = css("a").ok().map_or_default(|sel| {
        cell.select(&sel)
            .map(text)
            .filter(|s| !s.is_empty())
            .collect()
    });
    if fragments.is_empty() {
        let fallback = text(cell);
        if !fallback.is_empty() {
            fragments.push(fallback);
        }
    }
    let mut titles = Vec::new();
    let mut current = String::new();
    let mut depth: usize = 0;
    for fragment in fragments {
        if !current.is_empty() {
            if depth > 0 {
                current.push(' ');
            } else if titles.contains(&current) {
                current.clear();
            } else {
                titles.push(std::mem::take(&mut current));
            }
        }
        current.push_str(&fragment);
        let opened = fragment.chars().filter(|&c| c == '[' || c == '(').count();
        let closed = fragment.chars().filter(|&c| c == ']' || c == ')').count();
        depth = depth.saturating_add(opened).saturating_sub(closed);
    }
    if !current.is_empty() && !titles.contains(&current) {
        titles.push(current);
    }
    titles
}

fn parse_last_updated(doc: &Html) -> Option<String> {
    let raw = row(doc, "Lần cuối:")?
        .select(&css("span.timeago[datetime]").ok()?)
        .next()?
        .attr("datetime")?;
    let time = DateTime::parse_from_rfc3339(raw).ok()?;
    Some(
        (time.to_utc() + TimeDelta::hours(7))
            .format("%Y-%m-%d %H:%M")
            .to_string(),
    )
}

fn parse_up_votes(doc: &Html) -> Option<i64> {
    let sel = css(r"[wire\:initial-data]").ok()?;
    let data = doc
        .select(&sel)
        .filter_map(|el| el.attr("wire:initial-data"))
        .find(|raw| raw.contains("vote-manga"))?;
    UP_VOTE_RE
        .as_ref()?
        .captures(data)?
        .get(1)?
        .as_str()
        .parse()
        .ok()
}

fn parse_description(doc: &Html, base: &Url) -> Result<Option<String>, SourceError> {
    let mut desc = MarkdownDescription::default();
    if let Some(p) = doc
        .select(&css("p")?)
        .find(|e| text(*e).contains("Tóm tắt"))
        && let Some(summary) = p
            .next_siblings()
            .filter_map(ElementRef::wrap)
            .find(|e| e.value().name() == "p")
    {
        desc.description_html(&summary.inner_html(), base.as_str(), false);
    }
    Ok(desc.build())
}

fn parse_extra_info(doc: &Html, format: Option<&str>) -> Vec<ExtraInfo> {
    let mut extra = Vec::new();
    if let Some(value) = format {
        extra.push(ExtraInfo {
            label: "Định dạng".to_owned(),
            value: value.to_owned(),
        });
    }
    for (row_label, label) in [
        ("Nhóm dịch:", "Nhóm dịch"),
        ("Doujinshi:", "Doujinshi"),
        ("Thực hiện:", "Thực hiện"),
        ("Hoàn thiện:", "Hoàn thiện"),
    ] {
        if let Some(value) = row_value(doc, row_label) {
            extra.push(ExtraInfo {
                label: label.to_owned(),
                value,
            });
        }
    }
    if let Some(updated) = parse_last_updated(doc) {
        extra.push(ExtraInfo {
            label: "Lần cuối".to_owned(),
            value: updated,
        });
    }
    extra
}

fn scanlators_from(doc: &Html) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(raw) = row_value(doc, "Nhóm dịch:") {
        for part in raw.split(',') {
            let trimmed = part.trim();
            if !trimmed.is_empty() && !out.iter().any(|existing: &String| existing == trimmed) {
                out.push(trimmed.to_owned());
            }
        }
    }
    out
}

pub(crate) fn update(mut manga: SManga, r: &Response) -> Result<MangaUpdate, SourceError> {
    let (doc, base) = document(r)?;
    let title = doc
        .select(&css(
            "div.flex.flex-row.truncate.mb-4 span.grow.text-lg.ml-1.text-ellipsis.font-semibold",
        )?)
        .next()
        .map(text)
        .ok_or_else(|| SourceError::Other("Missing manga title".into()))?;
    let format = row_value(&doc, "Định dạng:");
    manga.description = parse_description(&doc, &base)?;
    manga.title = Some(title);
    manga.alt_titles = parse_alt_titles(&doc);
    manga.thumbnail_url = doc
        .select(&css(r"div.md\:col-span-2 div.cover-frame > div.cover")?)
        .next()
        .and_then(|e| cover(e, &base));
    let authors = values(&doc, "Tác giả:", "a[href*='/tac-gia/']")?;
    manga.author = (!authors.is_empty()).then(|| authors.join(", "));
    manga.artist.clone_from(&manga.author);
    manga.genres = values(&doc, "Thể loại:", "a[href*='/the-loai/']")?;
    manga.genre = (!manga.genres.is_empty()).then(|| manga.genres.join(", "));
    manga.original_language = format
        .as_deref()
        .and_then(comic_type_language)
        .map(str::to_owned);
    manga.content_rating = Some(ContentRating::Adults);
    manga.stats = MangaStats {
        views: row_value(&doc, "Lượt xem:")
            .as_deref()
            .and_then(parse_count),
        likes: parse_up_votes(&doc),
        followers: None,
    };
    manga.extra_info = parse_extra_info(&doc, format.as_deref());
    manga.status = match row(&doc, "Tình trạng:").map_or_default(text).to_lowercase() {
        s if s.contains("đang tiến hành") => STATUS_ONGOING,
        s if s.contains("hoàn thành") || s.contains("completed") => STATUS_COMPLETED,
        _ => STATUS_UNKNOWN,
    };
    manga.initialized = true;

    let scanlators = scanlators_from(&doc);
    let scanlator = (!scanlators.is_empty()).then(|| scanlators.join(", "));
    let mut links = css("ul.overflow-y-auto a[href^='/truyen/']:has(span.timeago)")?;
    if doc.select(&links).next().is_none() {
        links = css("a[href^='/truyen/']:has(span.timeago)")?;
    }
    let name_sel = css("span.text-ellipsis")?;
    let time_sel = css("span.timeago")?;
    let view_sel = css("div.flex > span:not(.timeago)")?;
    let chapters = doc
        .select(&links)
        .filter_map(|a| {
            let chapter_name = text(a.select(&name_sel).next()?);
            if chapter_name.is_empty() {
                return None;
            }
            let views = a
                .select(&view_sel)
                .next()
                .and_then(|el| parse_count(&text(el)));
            Some(SChapter {
                name: chapter_name,
                url: a.attr("href")?.into(),
                scanlator: scanlator.clone(),
                scanlators: scanlators.clone(),
                date_upload: a
                    .select(&time_sel)
                    .next()
                    .and_then(|t| DateTime::parse_from_rfc3339(t.attr("datetime")?).ok())
                    .map_or(0, |d| d.timestamp_millis()),
                stats: ChapterStats { views, likes: None },
                ..SChapter::default()
            })
        })
        .collect();
    Ok(MangaUpdate {
        manga,
        chapters,
        related: None,
    })
}
