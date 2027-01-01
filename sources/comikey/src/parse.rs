use crate::error;
use chrono::DateTime;
use ext_common::{
    Response,
    api::{
        MangasPage, SChapter, SManga, STATUS_COMPLETED, STATUS_ON_HIATUS, STATUS_ONGOING,
        STATUS_UNKNOWN, SourceError,
    },
};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use url::{Position, Url};

fn css(s: &str) -> Result<Selector, SourceError> {
    Selector::parse(s).map_err(|e| error(e.to_string()))
}

fn text(e: ElementRef<'_>) -> String {
    e.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn path(base: &Url, a: ElementRef<'_>) -> Option<String> {
    let url = base.join(a.attr("href")?).ok()?;
    Some(url[Position::BeforePath..].into())
}

fn image(base: &Url, item: ElementRef<'_>, selector: &Selector) -> Option<String> {
    Some(
        base.join(item.select(selector).next()?.attr("src")?)
            .ok()?
            .into(),
    )
}

pub(crate) fn list(response: &Response) -> Result<MangasPage, SourceError> {
    let base = Url::parse(&response.url).map_err(|e| error(e.to_string()))?;
    let doc = Html::parse_document(&response.text());
    let title = css("div.series-data span.title a")?;
    let excerpt = css("div.excerpt p")?;
    let desc = css("div.desc p")?;
    let genres = css("ul.category-listing li a")?;
    let img = css("div.image picture img")?;
    let mut mangas = Vec::new();
    for item in doc.select(&css("div.series-listing[data-view=list] > ul > li")?) {
        let a = item.select(&title).next().ok_or(SourceError::NotFound)?;
        let paragraphs = |selector: &Selector| {
            item.select(selector)
                .map(text)
                .collect::<Vec<_>>()
                .join(" ")
        };
        mangas.push(SManga {
            url: path(&base, a).ok_or(SourceError::NotFound)?,
            title: Some(text(a)),
            description: Some(format!("{}\n\n{}", paragraphs(&excerpt), paragraphs(&desc))),
            genre: Some(
                item.select(&genres)
                    .map(text)
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            thumbnail_url: image(&base, item, &img),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc
            .select(&css("ul.pagination li.next-page:not(.disabled)")?)
            .next()
            .is_some(),
    })
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

#[derive(Deserialize)]
struct Comic {
    link: String,
    name: String,
    author: Vec<Named>,
    artist: Vec<Named>,
    tags: Vec<Named>,
    description: String,
    excerpt: String,
    format: i32,
    full_cover: String,
    update_status: i32,
    update_text: String,
}

pub(crate) struct Detail {
    pub manga: SManga,
    pub related: Vec<SManga>,
    pub token: Option<String>,
    pub webtoon: bool,
}

fn names(items: Vec<Named>) -> String {
    items
        .into_iter()
        .map(|n| n.name)
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn status(code: i32, label: &str) -> i32 {
    let label = label.to_lowercase();
    match code {
        0 if label.starts_with("toda") => STATUS_ONGOING,
        0 if label.starts_with("em pausa") || label.starts_with("hiato") => STATUS_ON_HIATUS,
        1 => STATUS_COMPLETED,
        3 => STATUS_ON_HIATUS,
        4..=14 => STATUS_ONGOING,
        _ => STATUS_UNKNOWN,
    }
}

pub(crate) fn details(response: &Response, base: &str) -> Result<Detail, SourceError> {
    let doc = Html::parse_document(&response.text());
    let script = doc
        .select(&css("script#comic")?)
        .next()
        .ok_or(SourceError::NotFound)?;
    let mut data: Comic =
        serde_json::from_str(&script.inner_html()).map_err(|e| error(e.to_string()))?;
    if let Some(genre) = match data.format {
        0 => Some("Comic"),
        1 => Some("Manga"),
        2 => Some("Webtoon"),
        _ => None,
    } {
        data.tags.push(Named { name: genre.into() });
    }
    let manga = SManga {
        url: data.link,
        title: Some(data.name),
        author: Some(names(data.author)),
        artist: Some(names(data.artist)),
        description: Some(format!("\"{}\"\n\n{}", data.excerpt, data.description)),
        genre: Some(names(data.tags)),
        thumbnail_url: Some(format!("{base}{}", data.full_cover)),
        status: status(data.update_status, &data.update_text),
        ..SManga::default()
    };
    let token = doc
        .select(&css("script")?)
        .flat_map(|e| e.text())
        .find_map(|s| {
            let (_, tail) = s.split_once("GUNDAM.token")?;
            Some(tail.split_once("= \"")?.1.split_once("\";")?.0.to_owned())
        });
    let location = Url::parse(&response.url).map_err(|e| error(e.to_string()))?;
    let link = css("a")?;
    let img = css("img")?;
    let related = doc
        .select(&css("div.similar-series li")?)
        .filter_map(|item| {
            let a = item.select(&link).next()?;
            let title = a.attr("title").filter(|s| !s.trim().is_empty())?;
            Some(SManga {
                url: path(&location, a)?,
                title: Some(title.into()),
                thumbnail_url: image(&location, item, &img),
                ..SManga::default()
            })
        })
        .collect();
    Ok(Detail {
        manga,
        related,
        token,
        webtoon: data.format == 2,
    })
}

pub(crate) fn segments(url: &Url) -> Option<(&str, &str)> {
    let mut parts = url.path_segments()?;
    if parts.next()? != "comics" {
        return None;
    }
    Some((
        parts.next().filter(|s| !s.is_empty())?,
        parts.next().filter(|s| !s.is_empty())?,
    ))
}

pub(crate) fn episodes_url(
    id: &str,
    lang: &str,
    token: Option<&str>,
) -> Result<String, SourceError> {
    let scope = if token.is_some() {
        "comic"
    } else {
        "comic.public"
    };
    let mut url = Url::parse("https://gundam.comikey.net").map_err(|e| error(e.to_string()))?;
    url.path_segments_mut()
        .map_err(|()| SourceError::NotFound)?
        .extend([scope, id, "episodes"]);
    url.query_pairs_mut()
        .append_pair("language", &lang.to_lowercase());
    if let Some(token) = token {
        url.query_pairs_mut().append_pair("token", token);
    }
    Ok(url.as_str().replace('+', "%20"))
}

#[derive(Deserialize)]
struct Episodes {
    #[serde(default)]
    episodes: Vec<Episode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Episode {
    id: String,
    #[serde(default)]
    number: f32,
    title: String,
    subtitle: Option<String>,
    released_at: String,
    #[serde(default)]
    final_price: i32,
    #[serde(default)]
    owned: bool,
}

pub(crate) fn chapters(
    body: &[u8],
    slug: &str,
    lang: &str,
    webtoon: bool,
    hide: bool,
    now: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let data: Episodes = serde_json::from_slice(body).map_err(|e| error(e.to_string()))?;
    let prefix = match (webtoon, lang) {
        (true, _) => "episode",
        (false, "es") => "capitulo-espanol",
        (false, "id") => "bab-bahasa",
        _ => "chapter",
    };
    Ok(data
        .episodes
        .into_iter()
        .rev()
        .filter(|ep| !hide || ep.final_price == 0 || ep.owned)
        .filter_map(|ep| {
            let date_upload =
                DateTime::parse_from_rfc3339(&ep.released_at).map_or(0, |t| t.timestamp_millis());
            if date_upload > now {
                return None;
            }
            let id = ep.id.split_once('-').map_or(ep.id.as_str(), |(_, id)| id);
            let number = ep.number.to_string().replace('.', "-");
            let mut name = ep.title;
            if let Some(subtitle) = ep.subtitle {
                name.push_str(": ");
                name.push_str(&subtitle);
            }
            Some(SChapter {
                url: format!("/read/{slug}/{id}/{prefix}-{number}/"),
                name,
                chapter_number: ep.number,
                date_upload,
                ..SChapter::default()
            })
        })
        .collect())
}
