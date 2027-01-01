use super::{MangasPage, Response, SChapter, SManga, SourceError, Url, param};
use ext_common::api::{STATUS_COMPLETED, STATUS_ON_HIATUS, STATUS_ONGOING, STATUS_UNKNOWN};
use ext_common::markdown::MarkdownDescription;
use scraper::{ElementRef, Html, Selector};

fn css(selector: &str) -> Result<Selector, SourceError> {
    Selector::parse(selector).map_err(|error| SourceError::Other(error.to_string()))
}

fn text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn list(response: &Response, search: bool) -> Result<MangasPage, SourceError> {
    let doc = Html::parse_document(&response.text());
    if search
        && doc
            .select(&css("main > div.container > div[class^=bg-red] p")?)
            .next()
            .is_some()
    {
        return Err(SourceError::Other(
            "Límite de solicitudes alcanzado. Intente de nuevo en unos minutos.".into(),
        ));
    }
    let base = Url::parse(&response.url).map_err(|e| SourceError::Other(e.to_string()))?;
    let cards = css("div.comic-card")?;
    let links = css("a[href]")?;
    let titles = css("h3")?;
    let images = css("img.object-cover")?;
    let mangas = doc
        .select(&css("div.grid")?)
        .find(|grid| grid.select(&cards).next().is_some())
        .into_iter()
        .flat_map(|grid| grid.select(&cards))
        .filter_map(|card| {
            let href = base.join(card.select(&links).next()?.attr("href")?).ok()?;
            if !matches!(href.scheme(), "http" | "https") {
                return None;
            }
            let url = param(&href, "id")?;
            let title = text(card.select(&titles).next()?);
            let thumbnail_url = card.select(&images).next().map(|img| {
                img.attr("src")
                    .and_then(|src| base.join(src).ok())
                    .map_or_default(String::from)
            });
            (!title.is_empty()).then_some(SManga {
                url,
                title: Some(title),
                thumbnail_url,
                ..SManga::default()
            })
        })
        .collect();
    let has_next_page = doc
        .select(&css("div.flex > a")?)
        .any(|a| text(a).to_lowercase().contains("siguiente"));
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

pub(super) fn details(mut manga: SManga, html: &str) -> Result<SManga, SourceError> {
    let doc = Html::parse_document(html);
    let container = doc
        .select(&css("main > div.container")?)
        .next()
        .ok_or_else(|| {
            SourceError::Other("No se pudo encontrar la información del manga".into())
        })?;
    let first = |s: &str| Ok::<_, SourceError>(container.select(&css(s)?).next().map(text));
    manga.title = Some(
        first("h1")?.ok_or_else(|| SourceError::Other("Título del manga no encontrado".into()))?,
    );
    let mut description = MarkdownDescription::default();
    if let Some(synopsis) = first("p#synopsisText")? {
        description.description_text(&synopsis);
    }
    manga.description = description.build();
    manga.author = first("i[title=Autor] + span")?;
    let state = css("i[title=Estado]")?;
    let status = container
        .select(&css("span")?)
        .find(|s| s.select(&state).next().is_some())
        .map_or_default(text);
    manga.status = match status.to_lowercase().as_str() {
        "activo" => STATUS_ONGOING,
        "finalizado" => STATUS_COMPLETED,
        "abandonado" => 7,
        "pausado" => STATUS_ON_HIATUS,
        _ => STATUS_UNKNOWN,
    };
    let genres = container
        .select(&css("a.genre-tag")?)
        .map(text)
        .map(|s| {
            let mut chars = s.chars();
            chars.next().map_or_else(String::new, |c| {
                format!("{}{}", c.to_uppercase(), chars.as_str())
            })
        })
        .collect::<Vec<_>>();
    manga.genre = Some(genres.join(", "));
    manga.thumbnail_url = doc
        .select(&css(r#"meta[property="og:image"]"#)?)
        .next()
        .map(|e| e.attr("content").unwrap_or_default().into());
    manga.initialized = true;
    Ok(manga)
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ChapterList {
    #[serde(default)]
    pub html: String,
    pub current_page: Option<i32>,
    pub total_pages: Option<i32>,
}

pub(super) fn valid_key(key: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    key.split_once('.')
        .map_or_else(|| digits(key), |(a, b)| digits(a) && digits(b))
}

pub(super) fn chapters(html: &str, id: &str) -> Result<Vec<SChapter>, SourceError> {
    let doc = Html::parse_fragment(html);
    let link = css("a[data-chapter-key]")?;
    let title = css("h3")?;
    Ok(doc
        .select(&css("div.comic-card")?)
        .filter_map(|card| {
            let key = card
                .select(&link)
                .next()?
                .attr("data-chapter-key")
                .filter(|k| valid_key(k))?;
            Some(SChapter {
                url: format!("{key}#{id}"),
                name: text(card.select(&title).next()?),
                chapter_number: key.parse().ok()?,
                number: key
                    .parse::<f64>()
                    .ok()
                    .filter(|value| value.is_finite())
                    .map(ext_common::metadata::chapter_number_string),
                ..SChapter::default()
            })
        })
        .collect())
}
