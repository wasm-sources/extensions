use std::collections::HashSet;
use std::sync::LazyLock;

use ext_common::api::{ExtraInfo, Filter, FilterChange, SChapter, SManga, SourceError};
use ext_common::metadata::{chapter_number_string, rating_from_scale};
use regex::Regex;
use scraper::{ElementRef, Html};

use crate::date::parse_date;
use crate::filters::Genres;
use crate::html::{abs, error, first, select, strip_domain, text};
use crate::sites::Site;
use crate::{MangaThemesia, query_component};

const ORDERS: [(&str, &str); 4] = [
    ("Últimos", "latest"),
    ("A-Z", "title"),
    ("Z-A", "titlereverse"),
    ("Populares", "popular"),
];

const DEMOGRAPHIES: [(&str, &str); 6] = [
    ("Todos", "all"),
    ("Josei", "Josei"),
    ("Kodomo", "Kodomo"),
    ("Seinen", "Seinen"),
    ("Shoujo", "Shoujo"),
    ("Shounen", "Shounen"),
];

const TYPES: [&str; 10] = [
    "Comic",
    "Doujinshi",
    "Manga",
    "Manhua",
    "Manhwa",
    "Novela",
    "Oel",
    "One Shot",
    "One-Shot",
    "Webtoon",
];

static RATING: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"([\d.]+)/5 \(([1-9]\d*) votos").ok());

pub(crate) fn filters(genres: Option<&Genres>) -> Vec<Filter> {
    let mut list = vec![
        Filter::Select {
            name: "Ordenar por".to_owned(),
            values: ORDERS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "Demografía".to_owned(),
            values: DEMOGRAPHIES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Group {
            name: "Tipo".to_owned(),
            filters: TYPES
                .iter()
                .map(|name| Filter::CheckBox {
                    name: (*name).to_owned(),
                    default: false,
                })
                .collect(),
        },
    ];
    if let Some(genres) = genres {
        list.push(Filter::Group {
            name: "Género".to_owned(),
            filters: genres
                .iter()
                .map(|(name, _)| Filter::CheckBox {
                    name: name.clone(),
                    default: false,
                })
                .collect(),
        });
    } else {
        list.push(Filter::Separator {
            name: String::new(),
        });
        list.push(Filter::Header {
            name: "Pulse 'Restablecer' para cargar los filtros".to_owned(),
        });
    }
    list
}

pub(crate) fn search_url(
    base: &str,
    directory: &str,
    page: i32,
    query: &str,
    order: Option<&str>,
    changes: &[FilterChange],
    genres: &Genres,
) -> String {
    let mut pairs = vec![
        ("s".to_owned(), query.to_owned()),
        ("page".to_owned(), page.to_string()),
    ];
    if let Some(order) = order {
        pairs.push(("order".to_owned(), order.to_owned()));
    } else {
        let order_val = selected_option(changes, 0, &ORDERS);
        pairs.push(("order".to_owned(), order_val.to_owned()));
        let demo_val = selected_option(changes, 1, &DEMOGRAPHIES);
        pairs.push(("demografia".to_owned(), demo_val.to_owned()));
        for item in group_checked(changes, 2) {
            if let Some(name) = TYPES.get(item) {
                pairs.push(("tipos[]".to_owned(), (*name).to_owned()));
            }
        }
        for item in group_checked(changes, 3) {
            if let Some((name, _)) = genres.get(item) {
                pairs.push(("genre[]".to_owned(), name.clone()));
            }
        }
    }
    let encoded = pairs
        .iter()
        .map(|(k, v)| format!("{}={}", query_component(k), query_component(v)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{base}{directory}?{encoded}")
}

fn selected_option<'a>(changes: &[FilterChange], pos: i32, options: &[(&str, &'a str)]) -> &'a str {
    changes
        .iter()
        .rev()
        .find(|c| c.position == pos)
        .and_then(|c| c.select_state)
        .and_then(|s| usize::try_from(s).ok())
        .and_then(|idx| options.get(idx))
        .or_else(|| options.first())
        .map_or("", |(_, val)| *val)
}

fn group_checked(changes: &[FilterChange], pos: i32) -> Vec<usize> {
    let mut out = Vec::new();
    for change in changes {
        if change.position == pos
            && let Some(item) = change.group_change.as_deref()
            && item.check_box_state == Some(true)
            && let Ok(idx) = usize::try_from(item.position)
        {
            out.push(idx);
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

pub(crate) async fn fetch_genres(source: &MangaThemesia) -> Result<Genres, SourceError> {
    let doc = source
        .get_doc(format!(
            "{}{}",
            source.base_url(),
            source.site.manga_url_directory
        ))
        .await?;
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for el in select(doc.html.root_element(), "input[name='genre[]']")? {
        if let Some(val) = el.attr("value").filter(|v| !v.is_empty())
            && seen.insert(val.to_owned())
        {
            out.push((val.to_owned(), val.to_owned()));
        }
    }
    Ok(out)
}

pub(crate) fn apply_details(manga: &mut SManga, doc: &Html) -> Result<(), SourceError> {
    let root = doc.root_element();
    let primary = manga.title.as_deref().unwrap_or_default().trim();
    let mut alts = Vec::new();
    for el in select(
        root,
        "b:contains(Alternativos) + span a, b:contains(Sinonimos) + span a",
    )? {
        let val = text(el);
        if !val.is_empty()
            && !val.eq_ignore_ascii_case(primary)
            && !alts.iter().any(|existing: &String| existing == &val)
        {
            alts.push(val);
        }
    }
    manga.alt_titles = alts;
    if let Some(el) = first(root, ".thumbook .rating")? {
        let raw = text(el);
        if let Some(caps) = RATING.as_ref().and_then(|re| re.captures(&raw))
            && let (Some(score), Some(votes)) = (
                caps.get(1).and_then(|m| m.as_str().parse::<f64>().ok()),
                caps.get(2).and_then(|m| m.as_str().parse::<i32>().ok()),
            )
        {
            manga.rating = rating_from_scale(score, 5.0, Some(votes));
        }
    }
    let mut extra = Vec::new();
    for el in select(root, ".infox .fmed")? {
        if text(el).contains("no ha sido introducido") {
            continue;
        }
        if let (Some(label), Some(value)) = (first(el, "b")?, first(el, "time")?) {
            extra.push(ExtraInfo {
                label: text(label),
                value: text(value),
            });
        }
    }
    manga.extra_info = extra;
    Ok(())
}

pub(crate) fn chapter(el: ElementRef<'_>, site: &Site) -> Result<SChapter, SourceError> {
    let nums: Vec<String> = select(el, ".chapternum")?.into_iter().map(text).collect();
    let chapter_label = nums.first().map_or("", String::as_str);
    let rest = nums.get(1).map_or("", String::as_str);
    let group = rest.rsplit_once(" | ").map_or(rest, |(_, g)| g);
    let title_part = rest
        .strip_suffix(group)
        .unwrap_or(rest)
        .strip_suffix(" | ")
        .unwrap_or_else(|| rest.strip_suffix(group).unwrap_or(rest));
    let name = format!("{chapter_label} {title_part}").trim().to_owned();
    let href = first(el, ".dt a")?
        .and_then(|a| a.attr("href"))
        .ok_or_else(|| error("missing mangatv chapter link"))?;
    let base = url::Url::parse(&site.base_url).map_err(|err| error(err.to_string()))?;
    let full = abs(&base, href);
    let url = strip_domain(&full);
    let num_val = el
        .attr("data-num")
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(f64::NAN);
    let date_upload = first(el, ".chapterdate")?
        .map_or(0, |d| parse_date(&text(d), &site.date_pattern, &site.lang));
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "SChapter.chapter_number is f32"
    )]
    let chapter_number = if num_val.is_finite() {
        num_val as f32
    } else {
        -1.0
    };
    Ok(SChapter {
        url,
        name,
        chapter_number,
        number: Some(chapter_number_string(num_val)),
        scanlators: vec![group.to_owned()],
        date_upload,
        ..SChapter::default()
    })
}
