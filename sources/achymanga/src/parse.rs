use std::sync::LazyLock;

use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use ext_common::markdown::MarkdownDescription;
use regex::Regex;
use scraper::Html;
use serde_json::Map;
use url::Url;

use crate::date::relative_date;
use crate::html::{
    absolute, attr_or_null, first, first_in, raw_text, select_all, select_in, strip_domain, text,
};
use crate::manifest::{decode_urls, parse_manifest};

static MANIFEST_KEY_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    #[expect(clippy::unwrap_used, reason = "constant valid regex")]
    Regex::new(r"CLAVE_XOR\s*=\s*'([^']+)'").unwrap()
});

static PERMUTATION_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    #[expect(clippy::unwrap_used, reason = "constant valid regex")]
    Regex::new(r"PERMUTACION_16\s*=\s*\[([\d,\s]+)]").unwrap()
});

#[derive(Clone)]
pub(crate) struct SelectDef {
    pub param: String,
    pub label: String,
    pub options: Vec<(String, String)>,
}

fn missing(what: &str) -> SourceError {
    SourceError::Other(format!("missing {what}"))
}

fn manga(url: String, title: Option<String>, thumbnail_url: Option<String>) -> SManga {
    SManga {
        url,
        title,
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

pub(crate) fn series_list(doc: &Html, base: &Url, lang: &str) -> Result<MangasPage, SourceError> {
    let mut mangas = Vec::new();
    for card in select_all(doc, "a[data-series-card]")? {
        let kind = card.value().attr("data-tipo").unwrap_or_default();
        let idioma = card.value().attr("data-idioma").unwrap_or_default();
        if kind == "novela" || idioma != lang {
            continue;
        }
        let title = attr_or_null(card, "data-title").ok_or_else(|| missing("data-title"))?;
        let url = strip_domain(&absolute(base, card.value().attr("href")));
        mangas.push(manga(url, Some(title), attr_or_null(card, "data-cover")));
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

pub(crate) fn select_defs(doc: &Html) -> Result<Vec<SelectDef>, SourceError> {
    let mut defs = Vec::new();
    for select in select_all(doc, "form#filtros select:not([name=idioma])")? {
        let mut options = Vec::new();
        for option in select_in(select, "option")? {
            let value = option.value().attr("value").unwrap_or_default();
            if value != "novela" {
                options.push((value.to_owned(), text(option)));
            }
        }
        defs.push(SelectDef {
            param: select.value().attr("name").unwrap_or_default().to_owned(),
            label: select
                .value()
                .attr("aria-label")
                .unwrap_or_default()
                .to_owned(),
            options,
        });
    }
    Ok(defs)
}

fn first_text(doc: &Html, css: &str) -> Result<Option<String>, SourceError> {
    Ok(first(doc, css)?.map(text))
}

fn status_code(label: Option<&str>) -> i32 {
    match label.map(str::to_lowercase).as_deref() {
        Some("en curso" | "ongoing") => 1,
        Some("finalizada" | "completed") => 2,
        Some("en pausa" | "hiatus") => 6,
        Some("cancelado" | "cancelled") => 5,
        _ => 0,
    }
}

fn description(
    doc: &Html,
    base: &Url,
    title: &str,
) -> Result<(Option<String>, Vec<String>), SourceError> {
    let mut markdown = MarkdownDescription::default();
    if let Some(synopsis) = first(doc, "#sinopsis")? {
        markdown.description_html(&synopsis.html(), base.as_str(), false);
    }
    let alt_titles: Vec<String> = first_text(doc, "h1 ~ p[title]")?
        .unwrap_or_default()
        .split(" · ")
        .filter(|candidate| candidate.to_lowercase() != title.to_lowercase())
        .map(str::to_owned)
        .collect();
    markdown.alt_titles(&alt_titles, "Alternative Names");
    Ok((markdown.build(), alt_titles))
}

pub(crate) fn details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = first_text(doc, "h1")?.ok_or_else(|| missing("h1"))?;
    let (description, alt_titles) = description(doc, base, &title)?;
    let genres: Vec<String> = select_all(doc, "a.chip[href*='genero=']")?
        .into_iter()
        .map(text)
        .collect();
    let thumbnail_url =
        first(doc, "main img")?.map(|image| absolute(base, image.value().attr("src")));
    let status_label = first_text(doc, ".chip-active")?;
    Ok(SManga {
        url: String::new(),
        title: Some(title),
        artist: None,
        author: first_text(doc, "h1 + p")?,
        description,
        alt_titles,
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        genres,
        status: status_code(status_label.as_deref()),
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

pub(crate) fn chapters(doc: &Html, base: &Url, now_ms: i64) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters = Vec::new();
    for link in select_all(doc, "#grid-caps a[data-num]")? {
        let name = match first_in(link, "span")? {
            Some(span) => text(span),
            None => return Err(missing("chapter name")),
        };
        let uploaded = first_in(link, "span.muted")?.map(text);
        chapters.push(SChapter {
            url: strip_domain(&absolute(base, link.value().attr("href"))),
            name,
            date_upload: relative_date(uploaded.as_deref(), now_ms),
            number: Some(ext_common::metadata::chapter_number_string(
                link.value()
                    .attr("data-num")
                    .unwrap_or_default()
                    .trim()
                    .parse::<f64>()
                    .unwrap_or(f64::NAN),
            )),
            chapter_number: link
                .value()
                .attr("data-num")
                .and_then(|raw| raw.parse::<f32>().ok())
                .unwrap_or(-1.0),
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn capture(regex: &Regex, haystack: &str) -> Option<String> {
    regex
        .captures(haystack)
        .and_then(|captures| captures.get(1))
        .map(|group| group.as_str().to_owned())
}

pub(crate) fn page_list(doc: &Html) -> Result<Vec<Page>, SourceError> {
    let reader = select_all(doc, "script:not([src])")?
        .into_iter()
        .map(raw_text)
        .find(|script| MANIFEST_KEY_REGEX.is_match(script))
        .ok_or_else(|| missing("manifest script"))?;
    let key = capture(&MANIFEST_KEY_REGEX, &reader).ok_or_else(|| missing("manifest key"))?;
    let permutation = capture(&PERMUTATION_REGEX, &reader)
        .ok_or_else(|| missing("permutation"))?
        .replace(' ', "");
    let manifest_script = first(doc, "#datos-manifiesto-d")?
        .map(raw_text)
        .ok_or_else(|| missing("manifest data"))?;
    let manifest = parse_manifest(&manifest_script)?;
    decode_urls(&manifest, key.as_bytes())?
        .iter()
        .enumerate()
        .map(|(index, raw)| page(index, raw, &permutation))
        .collect()
}

fn page(index: usize, raw: &str, permutation: &str) -> Result<Page, SourceError> {
    let url = Url::parse(raw).map_err(|error| SourceError::Other(format!("page url: {error}")))?;
    let scrambled = url
        .query_pairs()
        .find(|(key, _)| key == "s")
        .is_some_and(|(_, value)| value == "1")
        || url.path().ends_with("_s.webp");
    let image_url = if scrambled {
        let mut fragmented = url;
        fragmented.set_fragment(Some(permutation));
        fragmented.to_string()
    } else {
        raw.to_owned()
    };
    Ok(Page {
        index: i32::try_from(index).unwrap_or(i32::MAX),
        url: String::new(),
        image_url: Some(image_url),
        music_key: None,
    })
}
