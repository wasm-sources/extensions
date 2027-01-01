use crate::{BASE, LIMIT, PROXY, error};
use ext_common::api::{
    ChapterThumbnail, ContentRating, ExternalLink, ExtraInfo, MangaRating, MangaTracker,
    MangaUpdate, MangasPage, ReadingMode, SChapter, SManga, STATUS_CANCELLED, STATUS_COMPLETED,
    STATUS_ONGOING, STATUS_UNKNOWN, STATUS_UPCOMING, SourceError,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::country_language;
use serde_json::{Value, json};
use std::collections::HashMap;

const CDN: &str = "aln.youtube-anime.com";

fn strings(v: &Value) -> impl Iterator<Item = &str> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str)
}
fn scalar(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
    }
}
pub(crate) fn card(v: &Value) -> Result<SManga, SourceError> {
    let id = v["_id"].as_str().ok_or_else(|| error("Missing manga ID"))?;
    let title = v["englishName"]
        .as_str()
        .or_else(|| v["name"].as_str())
        .ok_or_else(|| error("Missing name"))?;
    Ok(SManga {
        url: id.into(),
        title: Some(title.into()),
        thumbnail_url: v["thumbnail"].as_str().map(|url| {
            if url.starts_with("http") {
                url.into()
            } else {
                format!("{PROXY}/{CDN}/{url}?w=250")
            }
        }),
        ..SManga::default()
    })
}

pub(crate) fn list(v: &Value, popular: bool) -> Result<MangasPage, SourceError> {
    let items = v.as_array().ok_or_else(|| error("Missing manga list"))?;
    let mangas = items
        .iter()
        .filter_map(|v| {
            if popular {
                v.get("anyCard").filter(|m| !m.is_null())
            } else {
                Some(v)
            }
        })
        .map(card)
        .collect::<Result<_, _>>()?;
    Ok(MangasPage {
        mangas,
        has_next_page: items.len() == LIMIT,
    })
}

fn tag(name: &str) -> String {
    let Some((_, words)) = name.split_once(':') else {
        return name.into();
    };
    words
        .split('_')
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |c| {
                format!("{}{}", c.to_uppercase(), chars.as_str())
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn stats(m: &mut SManga, status: &Value) -> String {
    m.stats.views = scalar(&status["views"]).and_then(|s| s.parse().ok());
    let votes = scalar(&status["userScoreCount"]).and_then(|s| s.parse::<i32>().ok());
    let mut lines = vec![];
    if let Some(count) = votes.filter(|n| *n > 0)
        && let Some(score) =
            scalar(&status["userScoreAverValue"]).and_then(|s| s.parse::<f64>().ok())
    {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "Rounded percentage is clamped to 0 through 100"
        )]
        let score = (score.clamp(0.0, 10.0) * 10.0).round() as i32;
        let rating = MangaRating::clamped(score, Some(count));
        let halves = usize::try_from((rating.score + 4) / 10).unwrap_or_default();
        lines.push(format!(
            "{}{}{} {} ({count})",
            "★".repeat(halves / 2),
            "✬".repeat(halves % 2),
            "☆".repeat(5 - halves.div_ceil(2)),
            f64::from(rating.score) / 10.0
        ));
        m.rating = Some(rating);
    }
    if let Some(views) = m.stats.views {
        let digits = views.to_string();
        let mut text = String::new();
        for (i, c) in digits.char_indices() {
            if i > 0 && (digits.len() - i).is_multiple_of(3) {
                text.push(',');
            }
            text.push(c);
        }
        lines.push(format!("👁 {text}"));
    }
    lines.join("\n")
}

fn description(m: &mut SManga, v: &Value) -> Option<String> {
    let mut desc = MarkdownDescription::default();
    desc.info(&stats(m, &v["pageStatus"]));
    if let Some(html) = v["description"].as_str() {
        desc.description_html(html, BASE, true);
    }
    for (label, value) in [
        (
            "Year",
            v.pointer("/airedStart/year")
                .unwrap_or(&serde_json::Value::Null),
        ),
        ("Magazine", &v["magazine"]),
    ] {
        if let Some(value) = scalar(value).filter(|s| !s.is_empty()) {
            desc.field(label, Some(&value));
            m.extra_info.push(ExtraInfo {
                label: label.into(),
                value,
            });
        }
    }
    desc.alt_titles(&m.alt_titles, "Alternative Names");
    let mut links = vec![];
    for (tracker, key, label, host) in [
        (MangaTracker::AniList, "aniListId", "AniList", "anilist.co"),
        (
            MangaTracker::MyAnimeList,
            "malId",
            "MyAnimeList",
            "myanimelist.net",
        ),
    ] {
        if let Some(id) = scalar(&v[key]).filter(|s| !s.is_empty()) {
            let url = format!("https://{host}/manga/{id}");
            links.push((label.into(), url.clone()));
            m.external_links.push(ExternalLink {
                label: label.into(),
                url,
                language: None,
            });
            m.trackers.insert(tracker, id);
        }
    }
    desc.links(&links, "Links");
    desc.build()
}

fn manga(v: &Value) -> Result<SManga, SourceError> {
    if v.is_null() {
        return Err(error("Manga not found"));
    }
    let mut m = card(v)?;
    m.initialized = true;
    for title in [v["name"].as_str(), v["nativeName"].as_str()]
        .into_iter()
        .flatten()
        .chain(strings(&v["altNames"]))
    {
        let title = title.trim();
        if !title.is_empty()
            && !m
                .title
                .as_deref()
                .is_some_and(|t| t.trim().eq_ignore_ascii_case(title))
            && !m.alt_titles.iter().any(|t| t == title)
        {
            m.alt_titles.push(title.into());
        }
    }
    m.banner = v["banner"]
        .as_str()
        .filter(|s| s.starts_with("http"))
        .map(String::from);
    let author = strings(&v["authors"])
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(", ");
    m.author = (!author.is_empty()).then_some(author);
    m.status = match v["status"].as_str() {
        Some("Finished") => STATUS_COMPLETED,
        Some("Releasing") => STATUS_ONGOING,
        Some("Cancelled") => STATUS_CANCELLED,
        Some("Not Yet Released") => STATUS_UPCOMING,
        _ => STATUS_UNKNOWN,
    };
    m.original_language = v["countryOfOrigin"]
        .as_str()
        .and_then(country_language)
        .map(String::from);
    m.content_rating = (v["isAdult"] == true).then_some(ContentRating::Adults);
    m.reading_mode = strings(&v["tags"])
        .any(|s| s == "format:long_strip")
        .then_some(ReadingMode::LongStrip);
    for name in strings(&v["genres"])
        .map(String::from)
        .chain(strings(&v["tags"]).map(tag))
    {
        if !m.genres.contains(&name) {
            m.genres.push(name);
        }
    }
    m.genre = (!m.genres.is_empty()).then(|| m.genres.join(", "));
    if let Some(items) = v["relatedMangas"].as_array() {
        m.memo.insert(
            "relatedMangas".into(),
            items
                .iter()
                .map(|r| json!({"mangaId":r["mangaId"]}))
                .collect(),
        );
    }
    if !v["genres"].is_null() {
        m.memo.insert("genres".into(), v["genres"].clone());
    }
    m.description = description(&mut m, v);
    Ok(m)
}

fn number(v: &Value) -> Result<f64, SourceError> {
    scalar(v)
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| error("Invalid chapter number"))
}

fn chapter(
    v: &Value,
    id: &str,
    slug: Option<&str>,
    suffix: &regex::Regex,
) -> Result<SChapter, SourceError> {
    let num = &v["episodeIdNum"];
    let raw = scalar(num).ok_or_else(|| error("Missing chapter number"))?;
    let mut name = format!("Chapter {raw}");
    if let Some(notes) = v["notes"].as_str().filter(|s| !s.is_empty())
        && suffix
            .find(notes)
            .and_then(|m| m.as_str().parse::<f64>().ok())
            != Some(number(num)?)
    {
        name.push_str(": ");
        name.push_str(notes);
    }
    let thumbnail = strings(&v["thumbnails"])
        .find(|t| t.contains("_tbs/"))
        .and_then(|t| ChapterThumbnail::clamped(format!("https://{CDN}/{t}"), 16.0 / 9.0));
    let date_upload = v
        .pointer("/uploadDates/sub")
        .unwrap_or(&serde_json::Value::Null)
        .as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map_or(0, |d| d.timestamp_millis());
    let mut c = SChapter {
        chapter_number: raw.parse().map_err(error)?,
        url: slug.map_or_else(
            || raw.clone(),
            |s| format!("/read/{id}/{s}/chapter-{raw}-sub"),
        ),
        name,
        date_upload,
        thumbnail,
        ..SChapter::default()
    };
    c.memo.insert("mangaId".into(), id.into());
    Ok(c)
}

pub(crate) fn update(v: &Value, id: &str, slug: Option<&str>) -> Result<MangaUpdate, SourceError> {
    let manga = manga(&v["manga"])?;
    let mut index = HashMap::new();
    for item in v["episodeInfos"]
        .as_array()
        .ok_or_else(|| error("Missing chapter details"))?
    {
        index.insert(number(&item["episodeIdNum"])?.to_bits(), item);
    }
    let suffix = regex::Regex::new(r"\d+(?:\.\d+)?$").map_err(error)?;
    let chapters = v
        .pointer("/manga/availableChaptersDetail/sub")
        .unwrap_or(&serde_json::Value::Null)
        .as_array()
        .ok_or_else(|| error("Missing chapters"))?
        .iter()
        .map(|n| {
            let item = index
                .get(&number(n)?.to_bits())
                .ok_or_else(|| error("Missing chapter details"))?;
            chapter(item, id, slug, &suffix)
        })
        .collect::<Result<_, _>>()?;
    Ok(MangaUpdate {
        manga,
        chapters,
        related: None,
    })
}
