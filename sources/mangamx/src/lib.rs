#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use ext_common::api::SortSelection;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::mpsc::Sender;
use url::Url;

const BASE: &str = "https://manga-oni.com";
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
pub struct MangaMx {
    info: SourceInfo,
    net: Net,
    hidden: AtomicBool,
}

fn css(s: &str) -> Result<Selector, SourceError> {
    Selector::parse(s).map_err(|e| SourceError::Other(e.to_string()))
}

fn text(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs(base: &Url, el: ElementRef<'_>, key: &str) -> String {
    el.attr(key)
        .filter(|s| !s.is_empty())
        .and_then(|s| base.join(s).ok())
        .map_or_default(Into::into)
}

fn path(base: &Url, el: ElementRef<'_>) -> String {
    el.attr("href")
        .and_then(|s| base.join(s).ok())
        .map_or_default(|u| u[url::Position::BeforePath..].to_owned())
}

fn select(name: &str, items: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.into(),
        values: items.iter().map(|(s, _)| (*s).into()).collect(),
        default: 0,
    }
}

impl MangaMx {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            net,
            hidden: AtomicBool::new(false),
            info: SourceInfo {
                id: 2_202_687_009_511_923_782,
                name: "MangaOni".into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("MangaOni ({})", lang.to_uppercase()),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }

    async fn doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let r = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&r.text());
        let mut base = Url::parse(&r.url).map_err(|e| SourceError::Other(e.to_string()))?;
        if let Some(href) = doc
            .select(&css("base[href]")?)
            .next()
            .and_then(|el| el.attr("href"))
            && let Ok(u) = base.join(href)
        {
            base = u;
        }
        Ok((doc, base))
    }

    fn hide(&self) -> bool {
        self.hidden.load(Ordering::Relaxed)
    }

    async fn list(&self, url: String, latest: bool) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.doc(url).await?;
        let directory = base.path().starts_with("/directorio");
        let (row, link, attr) = if latest {
            ("div._1bJU3", "a[data-test=latest-update-name]", "data-src")
        } else if directory {
            ("#article-div a", "a", "data-src")
        } else {
            ("#article-div > div", "a", "src")
        };
        let links = css(link)?;
        let img = css("img")?;
        let div = css("div:nth-child(2)")?;
        let mut mangas = Vec::new();
        for item in doc.select(&css(row)?) {
            let (title, a) = if directory {
                (
                    item.select(&div).map(text).collect::<Vec<_>>().join(" "),
                    item,
                )
            } else {
                let a = item.select(&links).next().ok_or_else(missing_title)?;
                let title = if latest {
                    text(a)
                } else {
                    item.select(&links)
                        .map(text)
                        .find(|s| !s.is_empty())
                        .ok_or_else(missing_title)?
                };
                (title, a)
            };
            mangas.push(SManga {
                url: path(&base, a),
                title: Some(title),
                thumbnail_url: Some(
                    item.select(&img)
                        .next()
                        .map_or_default(|el| abs(&base, el, attr)),
                ),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: doc
                .select(&css("ul.pagination a[rel=next]")?)
                .next()
                .is_some(),
        })
    }
}

fn missing_title() -> SourceError {
    SourceError::Other("Title not found".into())
}

const STATUS: &[(&str, &str)] = &[
    ("Estado", "false"),
    ("En desarrollo", "1"),
    ("Completo", "0"),
];
const TYPES: &[(&str, &str)] = &[
    ("Todo", "false"),
    ("Mangas", "0"),
    ("Manhwas", "1"),
    ("One Shot", "2"),
    ("Manhuas", "3"),
    ("Novelas", "4"),
];
const GENRE: &[(&str, &str)] = &[
    ("Todos", "false"),
    ("Comedia", "1"),
    ("Drama", "2"),
    ("Acción", "3"),
    ("Escolar", "4"),
    ("Romance", "5"),
    ("Ecchi", "6"),
    ("Aventura", "7"),
    ("Shōnen", "8"),
    ("Shōjo", "9"),
    ("Deportes", "10"),
    ("Psicológico", "11"),
    ("Fantasía", "12"),
    ("Mecha", "13"),
    ("Gore", "14"),
    ("Yaoi", "15"),
    ("Yuri", "16"),
    ("Misterio", "17"),
    ("Sobrenatural", "18"),
    ("Seinen", "19"),
    ("Ficción", "20"),
    ("Harem", "21"),
    ("Webtoon", "25"),
    ("Histórico", "27"),
    ("Músical", "30"),
    ("Ciencia ficción", "31"),
    ("Shōjo-ai", "32"),
    ("Josei", "33"),
    ("Magia", "34"),
    ("Artes Marciales", "35"),
    ("Horror", "36"),
    ("Demonios", "37"),
    ("Supervivencia", "38"),
    ("Recuentos de la vida", "39"),
    ("Shōnen ai", "40"),
    ("Militar", "41"),
    ("Eroge", "42"),
    ("Isekai", "43"),
];
const ADULT: &[(&str, &str)] = &[
    ("Mostrar todo", "false"),
    ("Mostrar solo +18", "1"),
    ("No mostrar +18", "0"),
];
fn search_url(page: i32, query: &str, filters: &[FilterChange], hidden: bool) -> String {
    if !query.trim().is_empty() {
        let q = url::form_urlencoded::byte_serialize(query.as_bytes())
            .collect::<String>()
            .replace('+', "%20")
            .replace("%21", "!")
            .replace("%27", "'")
            .replace("%28", "(")
            .replace("%29", ")")
            .replace("%7E", "~");
        return format!("{BASE}/buscar?q={q}&p={page}");
    }
    let change = |pos| filters.iter().rev().find(|f| f.position == pos);
    let selected = |pos, values: &'static [(&'static str, &'static str)]| {
        change(pos)
            .and_then(|f| f.select_state)
            .and_then(|i| usize::try_from(i).ok())
            .and_then(|i| values.get(i))
            .map_or("false", |v| v.1)
    };
    let adult = if hidden { "0" } else { selected(6, ADULT) };
    let status = selected(3, STATUS);
    let kind = selected(4, TYPES);
    let genre = selected(5, GENRE);
    let sort = change(2).and_then(|f| f.sort_state.as_ref());
    let by = match sort.map(|s| s.index) {
        Some(1) => "id",
        Some(2) => "nombre",
        _ => "visitas",
    };
    let order = if sort.is_some_and(|s| s.ascending) {
        "asc"
    } else {
        "desc"
    };
    format!(
        "{BASE}/directorio?adulto={adult}&estado={status}&tipo={kind}&genero={genre}&filtro={by}&orden={order}&p={page}"
    )
}

fn date(raw: &str) -> i64 {
    chrono::NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S")
        .map_or(0, |d| d.and_utc().timestamp_millis() - 7 * 3_600_000)
}

fn pages(encoded: &str) -> Result<Vec<Page>, SourceError> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let bytes = encoded.as_bytes();
    let raw = STANDARD
        .decode(
            bytes
                .get(..bytes.len() / 4 * 4)
                .ok_or_else(|| SourceError::Other("invalid bytes index".to_owned()))?,
        )
        .map_err(|e| SourceError::Other(e.to_string()))?;
    let data = String::from_utf8_lossy(&raw);
    let path = data.split("||").next().unwrap_or_default();
    let list = data
        .split_once('[')
        .map_or_else(|| data.as_ref(), |(_, s)| s)
        .split(']')
        .next()
        .unwrap_or_default();
    Ok((0..)
        .zip(list.split(','))
        .map(|(index, file)| {
            let file = file
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(file);
            Page {
                index,
                url: String::new(),
                image_url: Some(format!("{path}{file}")),
                music_key: None,
            }
        })
        .collect())
}

#[async_trait]
impl Source for MangaMx {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let summary = "Ocultar el contenido erótico en mangas populares y filtros, no funciona en los mangas recientes ni búsquedas textuales.";
        Ok(vec![Preference::CheckBoxPreference {
            key: Some("showNSFWContent".into()),
            title: Some("Ocultar contenido +18".into()),
            summary: Some(summary.into()),
            visible: true,
            enabled: true,
            current_value: Some(self.hide()),
            default: false,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(hide) = value
        {
            self.hidden.store(hide, Ordering::Relaxed);
        }
        self.preferences().await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut filters = vec![
            Filter::Header {
                name: "NOTA: Se ignoran si se usa el buscador".into(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Sort {
                name: "Ordenar por".into(),
                values: vec!["Visitas".into(), "Recientes".into(), "Alfabético".into()],
                default: Some(SortSelection {
                    index: 0,
                    ascending: false,
                }),
            },
            select("Estado", STATUS),
            select("Tipo", TYPES),
            select("Géneros", GENRE),
        ];
        if !self.hide() {
            filters.push(select("Contenido +18", ADULT));
        }
        Ok(filters)
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let adult = if self.hide() { "0" } else { "false" };
        let url = format!(
            "{BASE}/directorio?genero=false&estado=false&filtro=visitas&tipo=false&adulto={adult}&orden=desc&p={page}"
        );
        self.list(url, false).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(format!("{BASE}/recientes?p={page}"), true).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.list(search_url(page, query, filters, self.hide()), false)
            .await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.doc(format!("{BASE}{}", manga.url)).await?;
        manga.title = Some(text(
            doc.select(&css("h1")?).next().ok_or_else(missing_title)?,
        ));
        manga.thumbnail_url = Some(
            doc.select(&css("img[src*=cover]")?)
                .next()
                .map_or_default(|el| abs(&base, el, "src")),
        );
        manga.description = doc.select(&css("div#sinopsis")?).next_back().map(|el| {
            el.children()
                .filter_map(|c| c.value().as_text().map(|t| t.text.as_ref()))
                .collect::<String>()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        });
        let info = doc
            .select(&css("div#info-i")?)
            .map(text)
            .collect::<Vec<_>>()
            .join(" ");
        manga.author = Some(if info.to_ascii_lowercase().contains("autor") {
            info.split_once("Autor:")
                .map_or(info.as_str(), |(_, s)| s)
                .split("Fecha:")
                .next()
                .unwrap_or_default()
                .trim()
                .into()
        } else {
            "N/A".into()
        });
        manga.artist.clone_from(&manga.author);
        manga.genre = Some(
            doc.select(&css("div#categ a")?)
                .map(text)
                .collect::<Vec<_>>()
                .join(", "),
        );
        manga.status = match doc
            .select(&css("strong")?)
            .filter(|el| text(*el).to_ascii_lowercase().contains("estado"))
            .find_map(|el| {
                el.next_siblings()
                    .find_map(ElementRef::wrap)
                    .filter(|s| s.value().name() == "span")
            })
            .map(text)
            .as_deref()
        {
            Some("En desarrollo") => 1,
            Some("Finalizado") => 2,
            _ => 0,
        };
        manga.initialized = true;
        let span = css("span")?;
        let chapters = doc
            .select(&css("div#c_list a")?)
            .map(|a| {
                let attr = |key| {
                    a.select(&span)
                        .find_map(|s| s.attr(key))
                        .unwrap_or_default()
                };
                SChapter {
                    name: text(a),
                    url: path(&base, a),
                    chapter_number: attr("data-num").parse().unwrap_or(-1.),
                    date_upload: date(attr("datetime")),
                    ..SChapter::default()
                }
            })
            .collect();
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, _) = self.doc(format!("{BASE}{}", chapter.url)).await?;
        let script = doc
            .select(&css("script")?)
            .flat_map(|el| el.text())
            .find(|s| s.contains("unicap"))
            .ok_or_else(|| SourceError::Other("unicap not found".into()))?;
        pages(script.split('\'').nth(1).unwrap_or(script))
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|m| format!("{BASE}{}", m.url)),
            chapters
                .iter()
                .map(|c| Some(format!("{BASE}{}", c.url)))
                .collect(),
        ))
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[test]
fn dates() {
    assert_eq!(date("1970-01-02 07:00:01"), 86_401_000);
    assert_eq!(date(""), 0);
}

#[test]
fn search_paths() {
    assert!(search_url(1, "", &[], true).contains("adulto=0"));
    assert_eq!(
        search_url(2, "a b", &[], true),
        format!("{BASE}/buscar?q=a%20b&p=2")
    );
}
