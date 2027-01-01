use std::sync::LazyLock;

use chrono::{NaiveDateTime, TimeZone};
use chrono_tz::Europe::Madrid;
use ext_common::api::{FilterChange, MangasPage, SChapter, SManga, SourceError, UpdateStrategy};
use regex::Regex;
use scraper::{ElementRef, Html};
use url::Url;

use crate::filters::{self, Genres};
use crate::html::{abs, error, first, select, strip_domain, text};
use crate::parse::{self, parse_details};
use crate::sites::Site;
use crate::{MangaThemesia, query_component};

static RATING: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"([\d.]+)/5 \((\d+)").ok());

fn escape_markdown(input: &str) -> String {
    input
        .chars()
        .flat_map(|ch| {
            if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<' | '`') {
                vec!['\\', ch]
            } else {
                vec![ch]
            }
        })
        .collect()
}

fn language_name(lang: &str) -> Result<&'static str, SourceError> {
    match lang {
        "es" => Ok("Español"),
        "en" => Ok("Ingles"),
        "pt-BR" => Ok("Português"),
        "fr" => Ok("Français"),
        "ru" => Ok("Pусский"),
        _ => Err(error(format!("unsupported Lector Hentai language {lang}"))),
    }
}

pub(crate) fn list_url(
    site: &Site,
    base: &str,
    page: i32,
    query: &str,
    order: Option<&str>,
    changes: &[FilterChange],
) -> Result<String, SourceError> {
    let kind = filters::selected(changes, 1, filters::LECTOR_TYPES);
    let sort = order.unwrap_or_else(|| filters::selected(changes, 2, filters::ORDER));
    let mut url = Url::parse(base).map_err(|err| error(err.to_string()))?;
    url.path_segments_mut()
        .map_err(|()| error("cannot extend site URL"))?
        .clear()
        .extend(["tipo", kind, ""]);
    let page = page.to_string();
    let mut pairs = Vec::new();
    if !query.is_empty() {
        pairs.push(("s", query));
    }
    pairs.push(("lenguaje", language_name(&site.lang)?));
    pairs.push(("page", page.as_str()));
    pairs.push(("order", sort));
    let encoded = pairs
        .iter()
        .map(|(key, value)| format!("{}={}", query_component(key), query_component(value)))
        .collect::<Vec<_>>()
        .join("&");
    url.set_query(Some(&encoded));
    Ok(url.into())
}

pub(crate) fn genres(doc: &Html) -> Result<Genres, SourceError> {
    if first(doc.root_element(), "ul.genrez")?.is_none() {
        return Err(error("Lector Hentai has no genre list"));
    }
    parse::genres(doc.root_element())
}

fn labelled<'a>(root: ElementRef<'a>, labels: &[&str]) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let mut found = Vec::new();
    for container in select(root, ".wd-full")? {
        let hit = select(container, "b")?.into_iter().any(|label| {
            let label = text(label).to_lowercase();
            labels.iter().any(|wanted| label.contains(wanted))
        });
        if hit {
            found.extend(select(container, "a")?);
        }
    }
    Ok(found)
}

pub(crate) fn genre_names(doc: &Html) -> Result<Vec<String>, SourceError> {
    Ok(labelled(doc.root_element(), &["generos", "tags"])?
        .into_iter()
        .map(text)
        .collect())
}

pub(crate) fn apply_details(manga: &mut SManga, doc: &Html) -> Result<(), SourceError> {
    let root = doc.root_element();
    let artist = labelled(root, &["artista"])?
        .into_iter()
        .map(text)
        .collect::<Vec<_>>()
        .join(", ");
    let artist = Some(artist).filter(|value| !value.is_empty());
    manga.artist.clone_from(&artist);
    manga.author = artist;
    manga.description = description(doc)?;
    manga.status = 2;
    manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
    Ok(())
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Last {
    #[default]
    Block,
    Inline,
    Rating,
}

#[derive(Default)]
struct Sections {
    items: Vec<String>,
    last: Last,
}

impl Sections {
    fn rating(&mut self, rating: String) {
        self.items.push(rating);
        self.last = Last::Rating;
    }

    fn inline(&mut self, text: Option<String>) {
        let Some(text) = text
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
        else {
            return;
        };
        match (self.last, self.items.last_mut()) {
            (Last::Rating, Some(last)) => {
                last.push('\n');
                last.push_str(&text);
            }
            (Last::Inline, Some(last)) => {
                last.push_str(" · ");
                last.push_str(&text);
            }
            _ => self.items.push(text),
        }
        self.last = Last::Inline;
    }

    fn build(self) -> Option<String> {
        if self.items.is_empty() {
            None
        } else {
            Some(self.items.join("\n\n"))
        }
    }
}

fn description(doc: &Html) -> Result<Option<String>, SourceError> {
    let root = doc.root_element();
    let mut sections = Sections::default();
    let rating = first(root, "[class^=resultMedia]")?.map(text);
    let captures = rating
        .as_deref()
        .and_then(|value| RATING.as_ref()?.captures(value));
    if let Some(captures) = captures
        && let Some(score) = captures.get(1).and_then(|m| m.as_str().parse::<f64>().ok())
    {
        let votes = captures
            .get(2)
            .and_then(|m| m.as_str().parse::<i64>().ok())
            .map_or(String::new(), |count| format!(" ({count})"));
        sections.rating(format!("{} {}{votes}", stars(score), number(score)));
    }
    let kind = info_link(root, ".imptdt:contains(Tipo) a")?;
    let section = info_link(root, ".imptdt:contains(Sección) a")?;
    sections.inline(joined_info(&[kind, section]));
    let revistas = labelled(root, &["revistas"])?
        .into_iter()
        .map(text)
        .filter(|value| !value.trim().is_empty())
        .map(|value| value.trim().to_owned())
        .collect::<Vec<_>>()
        .join(", ");
    let revistas = Some(revistas.trim().to_owned()).filter(|value| !value.is_empty());
    sections.inline(revistas.map(|value| {
        format!(
            "**{}:** {}",
            escape_markdown("Revistas"),
            escape_markdown(&value)
        )
    }));
    Ok(sections.build())
}

fn info_link(root: ElementRef<'_>, css: &str) -> Result<Option<String>, SourceError> {
    Ok(first(root, css)?.map(text))
}

fn joined_info(facts: &[Option<String>]) -> Option<String> {
    let kept = facts
        .iter()
        .flatten()
        .map(|fact| fact.trim())
        .filter(|fact| !fact.is_empty())
        .map(escape_markdown)
        .collect::<Vec<_>>();
    if kept.is_empty() {
        None
    } else {
        Some(kept.join(" · "))
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is clamped to 0..=10 before the conversion"
)]
fn stars(score: f64) -> String {
    let halves = (score * 10.0 / 5.0 - 0.5).ceil().clamp(0.0, 10.0) as usize;
    format!(
        "{}{}{}",
        "★".repeat(halves / 2),
        "✬".repeat(halves % 2),
        "☆".repeat(5 - halves.div_ceil(2))
    )
}

fn number(score: f64) -> String {
    let fixed = format!("{score:.2}");
    if fixed.contains('.') {
        fixed.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        fixed
    }
}

pub(crate) fn chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let root = doc.root_element();
    let link = first(root, "a.leer")?.ok_or_else(|| error("missing reader link"))?;
    let url = strip_domain(&abs(base, link.attr("href").unwrap_or_default()));
    let date_upload = first(root, ".fmed:contains(Publicado) time")?
        .and_then(|el| el.attr("datetime"))
        .map_or(0, parse_madrid);
    Ok(vec![SChapter {
        url,
        name: "Chapter".to_owned(),
        date_upload,
        ..SChapter::default()
    }])
}

fn parse_madrid(value: &str) -> i64 {
    NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S")
        .ok()
        .and_then(|naive| Madrid.from_local_datetime(&naive).earliest())
        .map_or(0, |date| date.timestamp_millis())
}

pub(crate) async fn by_url(source: &MangaThemesia, url: &Url) -> Result<MangasPage, SourceError> {
    let base_url = source.base_url();
    let base = Url::parse(&base_url).map_err(|err| error(err.to_string()))?;
    let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
    if url.host_str() != base.host_str()
        || segments.len() < 3
        || !matches!(
            *segments.first().ok_or(SourceError::NotFound)?,
            "manga" | "read"
        )
    {
        return Ok(MangasPage::default());
    }
    let doc = source
        .get_doc(format!(
            "{base_url}/manga/{}/{}",
            *segments.get(1).ok_or(SourceError::NotFound)?,
            *segments.get(2).ok_or(SourceError::NotFound)?
        ))
        .await?;
    let language = language_name(&source.site.lang)?;
    let idioma = first(doc.html.root_element(), ".imptdt:contains(Idioma) i")?.map(text);
    if idioma.as_deref() != Some(language) {
        return Ok(MangasPage::default());
    }
    let manga = parse_details(&doc.html, &doc.location, &doc.base, &source.site)?;
    Ok(MangasPage {
        mangas: vec![SManga {
            initialized: true,
            ..manga
        }],
        has_next_page: false,
    })
}
