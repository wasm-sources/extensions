use super::{
    BASE, Chapter, DIRS, DynastyScans, Filter, FilterChange, MangasPage, Request, Result, SManga,
    TYPES, Url, absolute, cached, encode, error,
};
use ext_common::api::TriState;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use std::collections::HashSet;

#[derive(Deserialize)]
struct OptionTag {
    id: i32,
    name: String,
    #[serde(default, rename = "type")]
    kind: String,
}
fn tags() -> Result<Vec<OptionTag>> {
    serde_json::from_str(include_str!("tags.json")).map_err(|e| error(e.to_string()))
}

pub(super) fn filters() -> Result<Vec<Filter>> {
    let mut out = vec![
        Filter::Select {
            name: "Sort".into(),
            values: [
                "Smart",
                "Best Match",
                "Alphabetical",
                "Date Added",
                "Release Date",
            ]
            .map(String::from)
            .to_vec(),
            default: 0,
        },
        Filter::Group {
            name: "Type".into(),
            filters: TYPES
                .iter()
                .map(|s| Filter::CheckBox {
                    name: (*s).into(),
                    default: true,
                })
                .collect(),
        },
        Filter::Header {
            name: "Note: Sort and Type may not always work".into(),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Group {
            name: "Tags".into(),
            filters: tags()?
                .into_iter()
                .map(|t| Filter::TriState {
                    name: t.name,
                    default: TriState::Ignore,
                })
                .collect(),
        },
    ];
    out.extend(["Author", "Scanlator", "Pairing"].map(|s| Filter::Text {
        name: s.into(),
        default: String::new(),
    }));
    out.push(Filter::Header{name:"Note: Author, Scanlator and Pairing filters require exact name. You can add multiple by comma (,) separation".into()});
    Ok(out)
}
fn css(s: &str) -> Result<Selector> {
    Selector::parse(s).map_err(|e| error(e.to_string()))
}
fn entry(dir: &str, slug: &str, title: String) -> SManga {
    SManga {
        url: format!("/{dir}/{slug}"),
        title: Some(title),
        thumbnail_url: cached(dir, slug),
        ..SManga::default()
    }
}
fn series(slug: &str) -> Option<&str> {
    slug.match_indices('_').find_map(|(i, _)| {
        let s = &slug[i + 1..];
        (s.strip_prefix("ch")
            .is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit() || c == '_'))
            || s.strip_prefix("volume_")
                .is_some_and(|v| v.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')))
        .then_some(&slug[..i])
    })
}
fn resolved(dir: &str, slug: &str, title: Option<String>) -> SManga {
    let (dir, slug, title) = if dir == "chapters"
        && let Some(series) = series(slug)
    {
        ("series", series, None)
    } else {
        (dir, slug, title)
    };
    let title = title.unwrap_or_else(|| {
        slug.split('_')
            .map(|s| {
                let mut chars = s.chars();
                chars
                    .next()
                    .map_or_default(|c| format!("{}{}", c.to_uppercase(), chars.as_str()))
            })
            .collect::<Vec<String>>()
            .join(" ")
    });
    entry(dir, slug, title)
}
fn link(url: &Url, title: Option<String>) -> Option<SManga> {
    let mut path = url.path_segments()?;
    let dir = path.next()?;
    if !DIRS.contains(&dir) {
        return None;
    }
    Some(resolved(dir, path.next()?, title))
}
fn distinct(mut mangas: Vec<SManga>, has_next_page: bool) -> MangasPage {
    let mut seen = HashSet::new();
    mangas.retain(|m| seen.insert(m.url.clone()));
    MangasPage {
        mangas,
        has_next_page,
    }
}
pub(super) fn popular(html: &str) -> Result<MangasPage> {
    let doc = Html::parse_document(html);
    let links = css("a.thumbnail")?;
    let mut mangas = vec![];
    for h in doc.select(&css("h4")?).filter(|h| {
        h.text()
            .collect::<String>()
            .contains("Most Popular of Past 7 Days")
    }) {
        for ul in h.next_siblings().filter_map(ElementRef::wrap).filter(|e| {
            e.value()
                .has_class("cover-list", scraper::CaseSensitivity::CaseSensitive)
        }) {
            for a in ul.select(&links) {
                if let Some(href) = a.attr("href")
                    && let Some(slug) = absolute(href)?.path_segments().and_then(|mut p| p.nth(1))
                {
                    mangas.push(resolved("chapters", slug, None));
                }
            }
        }
    }
    Ok(distinct(mangas, false))
}

#[derive(Deserialize)]
struct Browse {
    chapters: Vec<Chapter>,
    current_page: i32,
    total_pages: i32,
}

fn results(html: &str, selected: [bool; 5]) -> Result<MangasPage> {
    let doc = Html::parse_document(html);
    let mut mangas = doc
        .select(&css(
            ".chapter-list a.name, .chapter-list .doujin_tags a[href*='/doujins/']",
        )?)
        .filter_map(|a| {
            let url = absolute(a.attr("href")?).ok()?;
            let title = a
                .children()
                .filter_map(|n| n.value().as_text())
                .map(|t| t.text.as_ref())
                .collect::<String>();
            link(
                &url,
                Some(title.split_whitespace().collect::<Vec<_>>().join(" ")),
            )
        })
        .collect::<Vec<_>>();
    let first = mangas.first().cloned();
    mangas.retain(|m| {
        [0, 1, 3].into_iter().all(|i| {
            selected.get(i).copied().unwrap_or(false)
                || !m
                    .url
                    .starts_with(&format!("/{}/", (*DIRS.get(i).unwrap_or(&DIRS[0]))))
        })
    });
    if mangas.is_empty() {
        mangas.extend(first);
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&css(".pagination [rel=next]")?).next().is_some(),
    })
}

impl DynastyScans {
    pub(super) async fn added(&self, page: i32) -> Result<MangasPage> {
        let data: Browse = self
            .json(Request::get(format!(
                "{BASE}/chapters/added.json?page={page}"
            )))
            .await?;
        let mut mangas = vec![];
        for ch in data.chapters {
            let mut linked = false;
            for tag in ch.tags {
                if let Some(i) = TYPES.iter().position(|s| *s == tag.kind)
                    && i != 1
                {
                    linked |= i == 0;
                    mangas.push(entry(
                        DIRS.get(i).unwrap_or(&DIRS[0]),
                        &tag.permalink,
                        tag.name,
                    ));
                }
            }
            if !linked {
                mangas.push(entry("chapters", &ch.permalink, ch.title));
            }
        }
        Ok(distinct(mangas, data.current_page < data.total_pages))
    }
    async fn suggest(&self, kind: &str, name: &str) -> Result<i32> {
        let body = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("query", name)
            .finish();
        let data: Vec<OptionTag> = self
            .json(
                Request::post(format!("{BASE}/tags/suggest"), body.into_bytes())
                    .header("Content-Type", "application/x-www-form-urlencoded"),
            )
            .await?;
        data.into_iter()
            .find(|t| t.kind == kind && t.name.trim().to_lowercase() == name)
            .map(|t| t.id)
            .ok_or_else(|| error(format!("Unknown {kind}: {name}")))
    }
    pub(super) async fn find(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let manga = if url.host_str() == Some("dynasty-scans.com") {
                link(&url, None)
            } else {
                None
            };
            return Ok(distinct(manga.into_iter().collect(), false));
        }
        let change = |pos| filters.iter().rev().find(|f| f.position == pos);
        let sort = match change(0).and_then(|c| c.select_state) {
            Some(1) => "",
            Some(2) => "name",
            Some(3) => "created_at",
            Some(4) => "released_on",
            _ if query.is_empty() => "released_on",
            _ => "",
        };
        let mut selected = [true; 5];
        let tags = tags()?;
        let mut states = vec![TriState::Ignore; tags.len()];
        for f in filters {
            if let Some(inner) = f.group_change.as_deref()
                && let Ok(i) = usize::try_from(inner.position)
            {
                if f.position == 1
                    && let Some(v) = selected.get_mut(i)
                    && let Some(b) = inner.check_box_state
                {
                    *v = b;
                }
                if f.position == 4
                    && let Some(v) = states.get_mut(i)
                    && let Some(b) = inner.tri_state
                {
                    *v = b;
                }
            }
        }
        if !selected.contains(&true) {
            return Err(error("Select at least one type"));
        }
        let mut params = vec![format!("q={}", encode(query)), format!("sort={sort}")];
        for (kind, checked) in TYPES.iter().zip(selected) {
            if checked {
                params.push(format!("classes%5B%5D={kind}"));
            }
        }
        if !selected[1] && (selected[0] || selected[3]) {
            params.push("classes%5B%5D=Chapter".into());
        }
        for (state, key) in [(TriState::Include, "with"), (TriState::Exclude, "without")] {
            for (t, s) in tags.iter().zip(&states) {
                if *s == state {
                    params.push(format!("{key}%5B%5D={}", t.id));
                }
            }
        }
        for (pos, kind) in [(5, "Author"), (6, "Scanlator"), (7, "Pairing")] {
            if let Some(text) = change(pos).and_then(|c| c.text_state.as_deref()) {
                for name in text.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    let id = self.suggest(kind, &name.to_lowercase()).await?;
                    params.push(format!("with%5B%5D={id}"));
                }
            }
        }
        if page > 1 {
            params.push(format!("page={page}"));
        }
        let r = self
            .send(Request::get(format!("{BASE}/search?{}", params.join("&"))))
            .await?
            .success()?;
        results(&r.text(), selected)
    }
}
