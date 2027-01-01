use std::fmt::Write as _;
use std::sync::LazyLock;

use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{Filter, MangasPage, Page, SChapter, SManga, SourceError};
use regex::Regex;
use scraper::{Html, Selector};
use url::Url;

use crate::dto::{MangaDto, unescape_entities};
use crate::html::{abs_url, each_text, first, image_url, jsoup_text, parse_selector, text_of};
use crate::markdown::MarkdownBuilder;

pub(crate) const BASE_URL: &str = "https://pandasuki.net";
pub(crate) const API_PATH: &str = "/wp-json/wp/v2";
pub(crate) const FILTER_FETCH_HINT: &str = "Toque em 'Redefinir' para carregar os filtros";

pub(crate) const SORTS: &[(&str, &str); 3] = &[
    ("Mais vistos", "post_views"),
    ("Mais recentes", "date"),
    ("Título", "title"),
];

static ALT_TITLE_SEPARATOR: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[/;]").ok());
static PAGE_DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^([0-9]{2})/([0-9]{2})/([0-9]{4})$").ok());

fn encode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    parse_selector(css)
}

pub(crate) fn build_filters() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Ordenar por".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: FILTER_FETCH_HINT.to_owned(),
        },
    ]
}

#[must_use]
pub(crate) fn sort_options(index: Option<i32>) -> (&'static str, &'static str) {
    let index = index
        .and_then(|value| usize::try_from(value).ok())
        .filter(|index| *index < SORTS.len())
        .unwrap_or(0);
    let (_, order_by) = *SORTS.get(index).unwrap_or(&SORTS[0]);
    let order = if order_by == "title" { "asc" } else { "desc" };
    (order_by, order)
}

#[must_use]
pub(crate) fn manhwa_api_url(
    page: i32,
    search: Option<&str>,
    order_by: &str,
    order: Option<&str>,
) -> String {
    let mut url = format!(
        "{}{API_PATH}/manhwa?page={page}&per_page=20&_embed={}&_fields={}",
        BASE_URL,
        encode("wp:featuredmedia"),
        encode("slug,title,_links.wp:featuredmedia,_embedded")
    );
    if let Some(query) = search {
        let _formatted = write!(url, "&search={}", encode(query));
    }
    let _formatted = write!(url, "&orderby={}", encode(order_by));
    if let Some(order) = order {
        let _formatted = write!(url, "&order={}", encode(order));
    }
    url
}

pub(crate) fn parse_manhwa_list(body: &[u8]) -> Result<Vec<SManga>, SourceError> {
    let items: Vec<MangaDto> =
        serde_json::from_slice(body).map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(items
        .into_iter()
        .map(|item| {
            let thumbnail_url = item.thumbnail();
            SManga {
                url: item.slug(),
                title: Some(unescape_entities(&item.rendered_title())),
                thumbnail_url,
                ..SManga::default()
            }
        })
        .collect())
}

fn path_segment(url: &Url, index: usize) -> Result<String, SourceError> {
    url.path_segments()
        .and_then(|mut segments| segments.nth(index))
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other(format!("java.lang.IndexOutOfBoundsException: {index}")))
}

pub(crate) fn parse_latest(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_sel = selector(".elementor-widget-loop-grid .e-loop-item")?;
    let link_sel = selector("a[href*=\"/manhwa/\"]")?;
    let title_sel = selector(".elementor-heading-title")?;
    let img_sel = selector("img")?;
    let mut mangas = Vec::new();
    for item in doc.select(&item_sel) {
        let link = item
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?;
        let manga_url = Url::parse(&abs_url(base, link, "href"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let title = item
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?;
        let thumbnail_url = item
            .select(&img_sel)
            .next()
            .and_then(|img| image_url(base, img, BASE_URL));
        mangas.push(SManga {
            url: path_segment(&manga_url, 1)?,
            title: Some(jsoup_text(title)),
            thumbnail_url,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

fn info_value(infos: &[String], label: &str) -> Option<String> {
    let prefix = format!("{label}:");
    infos
        .iter()
        .find(|item| item.starts_with(&prefix))
        .and_then(|item| item.split_once(':'))
        .map(|(_, value)| value.trim())
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn status_code(text: Option<String>) -> i32 {
    match text.map(|value| value.to_lowercase()).as_deref() {
        Some("lançamento") => 1,
        Some("em andamento") => 4,
        Some("hiato") => 6,
        Some("concluído") => 2,
        _ => 0,
    }
}

pub(crate) fn parse_details(
    doc: &Html,
    base: &Url,
    response_url: &Url,
) -> Result<SManga, SourceError> {
    let post_sel = selector("[data-elementor-type=single-post]")?;
    let info_sel = selector(".elementor-post-info__item--type-custom")?;
    let title_sel = selector(".elementor-widget-theme-post-title h1")?;
    let cover_sel = selector(".elementor-widget-theme-post-featured-image img")?;
    let alt_sel = selector(".elementor-widget-theme-post-title + .elementor-widget-heading")?;
    let genre_sel = selector("a[href*=\"/genero/\"]")?;
    let status_sel = selector(".status-manhwa")?;
    let description_sel = selector(".elementor-widget-text-editor")?;

    let post = first(doc, &post_sel)
        .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?;
    let infos = each_text(doc, &info_sel);
    let alt_titles = post
        .select(&alt_sel)
        .next()
        .map(jsoup_text)
        .map_or_else(Vec::new, |text| {
            ALT_TITLE_SEPARATOR.as_ref().map_or_else(
                || vec![text.clone()],
                |re| re.split(&text).map(|part| part.trim().to_owned()).collect(),
            )
        });

    let title = post
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?;
    let thumbnail_url = post
        .select(&cover_sel)
        .next()
        .and_then(|img| image_url(base, img, BASE_URL));
    let genre = {
        let joined = each_text(doc, &genre_sel).join(", ");
        if joined.is_empty() {
            None
        } else {
            Some(joined)
        }
    };
    let status = status_code(text_of(post.select(&status_sel).next()));
    let description = {
        let mut builder = MarkdownBuilder::new();
        builder
            .description_html(post.select(&description_sel).next(), base, false)
            .field(
                "Ano de lançamento",
                info_value(&infos, "Ano de Lançamento").as_deref(),
            )
            .alt_titles(alt_titles.clone(), "Títulos alternativos");
        builder.build()
    };

    Ok(SManga {
        url: path_segment(response_url, 1)?,
        title: Some(jsoup_text(title)),
        thumbnail_url,
        artist: info_value(&infos, "Arte"),
        author: info_value(&infos, "Roteiro"),
        alt_titles,
        extra_info: [("Ano de lançamento", info_value(&infos, "Ano de Lançamento"))]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|v| !v.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.into(),
                        value,
                    })
            })
            .collect(),
        description,
        genre,
        status,
        ..SManga::default()
    })
}

pub(crate) fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = selector(".lista-capitulos-container a.capitulo-item")?;
    let title_sel = selector(".capitulo-titulo")?;
    let date_sel = selector(".capitulo-data")?;
    let mut chapters = Vec::new();
    for item in doc.select(&item_sel) {
        let url = Url::parse(&abs_url(base, item, "href"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let title = item
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?;
        chapters.push(SChapter {
            url: path_segment(&url, 1)?,
            name: jsoup_text(title),
            date_upload: parse_page_date(text_of(item.select(&date_sel).next()).as_deref()),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

pub(crate) fn parse_page_list(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let image_sel = selector("#paginas img")?;
    Ok(doc
        .select(&image_sel)
        .enumerate()
        .map(|(index, img)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: image_url(base, img, BASE_URL),
            music_key: None,
        })
        .collect())
}

#[must_use]
pub(crate) fn parse_page_date(raw: Option<&str>) -> i64 {
    let Some(re) = PAGE_DATE_RE.as_ref() else {
        return 0;
    };
    let Some(captures) = raw.and_then(|raw| re.captures(raw)) else {
        return 0;
    };
    let number = |index: usize| {
        captures
            .get(index)
            .and_then(|m| m.as_str().parse::<u32>().ok())
    };
    let (Some(day), Some(month), Some(year)) = (number(1), number(2), number(3)) else {
        return 0;
    };
    let Some(date) = NaiveDate::from_ymd_opt(i32::try_from(year).unwrap_or(0), month, day) else {
        return 0;
    };
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    FixedOffset::west_opt(3 * 3600).map_or(0, |zone| {
        zone.from_local_datetime(&midnight)
            .single()
            .map_or(0, |dt| dt.timestamp_millis())
    })
}

#[must_use]
pub(crate) fn manga_page_url(manga_url: &str) -> String {
    format!("{BASE_URL}/manhwa/{manga_url}/")
}

#[must_use]
pub(crate) fn chapter_page_url(chapter_url: &str) -> String {
    format!("{BASE_URL}/capitulo/{chapter_url}/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sort_options_pick_the_api_order() {
        assert_eq!(sort_options(None), ("post_views", "desc"));
        assert_eq!(sort_options(Some(1)), ("date", "desc"));
        assert_eq!(sort_options(Some(2)), ("title", "asc"));
        assert_eq!(sort_options(Some(9)), ("post_views", "desc"));
    }

    #[test]
    fn manhwa_api_urls_match_the_wordpress_parameters() {
        assert_eq!(
            manhwa_api_url(1, None, "post_views", None),
            "https://pandasuki.net/wp-json/wp/v2/manhwa?page=1&per_page=20&_embed=wp%3Afeaturedmedia&_fields=slug%2Ctitle%2C_links.wp%3Afeaturedmedia%2C_embedded&orderby=post_views"
        );
        assert_eq!(
            manhwa_api_url(2, Some("love"), "post_views", Some("desc")),
            "https://pandasuki.net/wp-json/wp/v2/manhwa?page=2&per_page=20&_embed=wp%3Afeaturedmedia&_fields=slug%2Ctitle%2C_links.wp%3Afeaturedmedia%2C_embedded&search=love&orderby=post_views&order=desc"
        );
    }

    #[test]
    fn page_dates_are_sao_paulo_midnights() {
        assert_eq!(parse_page_date(Some("09/09/2026")), 1_788_922_800_000);
        assert_eq!(parse_page_date(Some("32/09/2026")), 0);
        assert_eq!(parse_page_date(Some("9/9/2026")), 0);
        assert_eq!(parse_page_date(None), 0);
    }

    #[test]
    fn detail_lines_are_split_on_the_first_colon() {
        let infos = vec![
            "09/09/2026".to_owned(),
            "Roteiro: Dry Fish Girl".to_owned(),
            "Arte: Hot Fuzzy Comics".to_owned(),
            "Ano de Lançamento: 2024".to_owned(),
        ];
        assert_eq!(
            info_value(&infos, "Roteiro").as_deref(),
            Some("Dry Fish Girl")
        );
        assert_eq!(
            info_value(&infos, "Ano de Lançamento").as_deref(),
            Some("2024")
        );
        assert_eq!(info_value(&infos, "Editora"), None);
    }
}
