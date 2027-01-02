#[cfg(target_arch = "wasm32")]
mod wasm;
use async_trait::async_trait;
use ext_common::api::{
    Filter, FilterChange, MangaUpdate, MangasPage, Page, SChapter, SManga, Source, SourceError,
    SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use std::sync::Arc;
use url::Url;
const BASE: &str = "https://orckumangas.com";
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
pub struct OrckuMangas {
    info: SourceInfo,
    net: Net,
    genres: tokio::sync::OnceCell<Vec<(String, String)>>,
    now: Clock,
}
const SORT: &[(&str, &str)] = &[
    ("Más recientes", "recientes"),
    ("Más vistos", "vistas"),
    ("Mejor puntuados", "rating"),
    ("Más capítulos", "capitulos"),
    ("A–Z", "alfabetico"),
];
const TYPE: &[(&str, &str)] = &[
    ("Todos", ""),
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
];
const STATUS: &[(&str, &str)] = &[
    ("Cualquiera", ""),
    ("En emisión", "ongoing"),
    ("Finalizado", "completed"),
    ("En pausa", "hiatus"),
    ("Cancelado", "cancelled"),
];
fn css(s: &str) -> Result<Selector, SourceError> {
    Selector::parse(s).map_err(|e| SourceError::Other(e.to_string()))
}
fn text(e: ElementRef<'_>) -> String {
    e.text()
        .collect::<Vec<_>>()
        .join("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
fn attr(base: &Url, e: ElementRef<'_>, key: &str) -> String {
    e.attr(key)
        .and_then(|s| base.join(s).ok())
        .map_or_default(Into::into)
}
fn path(base: &Url, e: ElementRef<'_>) -> String {
    e.attr("href")
        .and_then(|s| base.join(s).ok())
        .map_or_default(|u| u[url::Position::BeforePath..].to_owned())
}
fn select(name: &str, options: &[(&str, &str)], default: i32) -> Filter {
    Filter::Select {
        name: name.into(),
        values: options.iter().map(|v| v.0.into()).collect(),
        default,
    }
}
fn date(s: &str, now: i64) -> i64 {
    if s.to_lowercase().contains("hace") {
        let n = s
            .chars()
            .filter(char::is_ascii_digit)
            .collect::<String>()
            .parse::<i64>()
            .unwrap_or(0);
        if s.contains("mes") || s.contains("año") {
            let months = if s.contains("año") {
                n.saturating_mul(12)
            } else {
                n
            };
            return u32::try_from(months)
                .ok()
                .and_then(|n| {
                    chrono::DateTime::from_timestamp_millis(now + 25_200_000)
                        .and_then(|d| d.checked_sub_months(chrono::Months::new(n)))
                })
                .map_or(now, |d| d.timestamp_millis() - 25_200_000);
        }
        let unit = if s.contains("segundo") {
            1000
        } else if s.contains("minuto") {
            60_000
        } else if s.contains("hora") {
            3_600_000
        } else if s.contains("día") || s.contains("dia") {
            86_400_000
        } else if s.contains("semana") {
            604_800_000
        } else {
            0
        };
        return now - n * unit;
    }
    chrono::NaiveDate::parse_from_str(s, "%d/%m/%Y")
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map_or(0, |d| d.and_utc().timestamp_millis() - 25_200_000)
}
impl OrckuMangas {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        let name = "Orcku Mangas";
        Self {
            net,
            genres: tokio::sync::OnceCell::new(),
            now,
            info: SourceInfo {
                id: 1_548_462_712_480_376_358,
                name: name.into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{name} ({})", lang.to_uppercase()),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }
    async fn doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let mut request = Request::get(url);
        request
            .headers
            .push(("Cookie".into(), "orcku_mayor_edad=1".into()));
        let r = self.net.send(request).await?.success()?;
        let base = Url::parse(&r.url).map_err(|e| SourceError::Other(e.to_string()))?;
        Ok((Html::parse_document(&r.text()), base))
    }
    async fn list(&self, url: &str, latest: bool) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.doc(url).await?;
        let row = if latest {
            "#latestGrid div.reveal a[href*=\"ficha?id=\"]"
        } else {
            "ul.grid li a[href*=\"ficha?id=\"]"
        };
        let title = css(if latest {
            "span.line-clamp-2"
        } else {
            "span.truncate"
        })?;
        let img = css("img")?;
        let mut mangas = Vec::new();
        for el in doc.select(&css(row)?) {
            let m = SManga {
                url: path(&base, el),
                title: el.select(&title).next().map(text),
                thumbnail_url: el.select(&img).next().map(|e| attr(&base, e, "src")),
                ..SManga::default()
            };
            if !latest || !mangas.iter().any(|v: &SManga| v.url == m.url) {
                mangas.push(m);
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page: !latest && doc.select(&css("a[rel=next]")?).next().is_some(),
        })
    }
    async fn load_genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        let (doc, _) = self.doc(&format!("{BASE}/biblioteca")).await?;
        let mut genres: Vec<(String, String)> = Vec::new();
        for option in doc.select(&css("select#genero option")?) {
            let label = text(option);
            let value = option.attr("value").unwrap_or_default().to_owned();
            if let Some(item) = genres.iter_mut().find(|item| item.0 == label) {
                item.1 = value;
            } else {
                genres.push((label, value));
            }
        }
        if genres.is_empty() {
            return Err(SourceError::Other("Missing genre options".into()));
        }
        Ok(genres)
    }
    fn search_url(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
        popular: bool,
    ) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{BASE}/biblioteca"))
            .map_err(|e| SourceError::Other(e.to_string()))?;
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("page", &page.to_string());
            if !query.trim().is_empty() {
                q.append_pair("search", query);
            }
            if popular {
                q.append_pair("sort", "vistas");
            } else {
                let genres = self.genres.get();
                let shift = i32::from(genres.is_some());
                for (i, key, options, default) in [
                    (0, "sort", SORT, 1),
                    (1 + shift, "type", TYPE, 0),
                    (2 + shift, "status", STATUS, 0),
                ] {
                    let index = filters
                        .iter()
                        .find(|f| f.position == i)
                        .and_then(|f| f.select_state)
                        .and_then(|v| usize::try_from(v).ok())
                        .unwrap_or(default);
                    if let Some(v) = options.get(index) {
                        q.append_pair(key, v.1);
                        if i == 0
                            && let Some(genres) = genres
                        {
                            let state = filters
                                .iter()
                                .find(|f| f.position == 1)
                                .and_then(|f| f.select_state)
                                .and_then(|v| usize::try_from(v).ok())
                                .unwrap_or_default();
                            if let Some((_, value)) = genres.get(state) {
                                q.append_pair("genre", value);
                            }
                        }
                    }
                }
            }
        }
        Ok(url.to_string())
    }
    fn chapters(&self, doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
        let name = css("span.font-semibold")?;
        let info = css("span.text-ink-dim")?;
        Ok(doc
            .select(&css("ul#chList li[id^=ch-] a[href*=\"capitulo?id=\"]")?)
            .map(|e| {
                let raw = e.select(&info).next().map_or_default(text);
                let (scan, d) = raw.split_once(" · ").unwrap_or((&raw, &raw));
                SChapter {
                    url: path(base, e),
                    name: e.select(&name).next().map_or_default(text),
                    scanlators: (!raw.is_empty())
                        .then(|| scan.to_owned())
                        .into_iter()
                        .collect(),
                    date_upload: date(d, (self.now)()),
                    ..SChapter::default()
                }
            })
            .collect())
    }
}
#[async_trait]
impl Source for OrckuMangas {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut out = vec![
            select("Ordenar por", SORT, 1),
            select("Tipo", TYPE, 0),
            select("Estado", STATUS, 0),
        ];
        if let Some(genres) = self.genres.get() {
            out.insert(
                1,
                Filter::Select {
                    name: "Género".into(),
                    values: genres.iter().map(|(name, _)| name.clone()).collect(),
                    default: 0,
                },
            );
        } else {
            let _preload = self.genres.get_or_try_init(|| self.load_genres()).await;
            out.extend([
                Filter::Separator {
                    name: String::new(),
                },
                Filter::Header {
                    name: "Pulse 'Restablecer' para cargar los filtros".into(),
                },
            ]);
        }
        Ok(out)
    }
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(&self.search_url(page, "", &[], true)?, false)
            .await
    }
    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.list(&format!("{BASE}/"), true).await
    }
    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let id = url
                .query_pairs()
                .find(|(key, _)| key == "id")
                .and_then(|(_, value)| value.parse::<i32>().ok());
            let mangas = if url.host_str() == Some("orckumangas.com") && url.path() == "/ficha" {
                if let Some(id) = id {
                    let manga = SManga {
                        url: format!("/ficha?id={id}"),
                        ..SManga::default()
                    };
                    vec![
                        self.manga_update(manga, Vec::new(), true, false)
                            .await?
                            .manga,
                    ]
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            };
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let _preload = self.genres.get_or_try_init(|| self.load_genres()).await;
        self.list(&self.search_url(page, query, filters, false)?, false)
            .await
    }
    async fn manga_update(
        &self,
        mut m: SManga,
        mut chapters: Vec<SChapter>,
        details: bool,
        fetch: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if details {
            let (doc, base) = self.doc(&format!("{BASE}{}", m.url)).await?;
            m.title = doc.select(&css("main#contenido h1")?).next().map(text);
            m.thumbnail_url = doc
                .select(&css("section[data-ficha] img")?)
                .next()
                .map(|e| attr(&base, e, "src"));
            let get = |label: &str| -> Result<Option<String>, SourceError> {
                {
                    let dt = css("dt")?;
                    let dd = css("dd")?;
                    Ok(doc
                        .select(&css("#panel-info dl div")?)
                        .find(|e| e.select(&dt).any(|d| text(d).contains(label)))
                        .and_then(|e| e.select(&dd).next())
                        .map(text))
                }
            };
            m.author = get("Autor")?;
            m.artist = get("Artista")?;
            m.status = match get("Estado")?.unwrap_or_default().to_lowercase().as_str() {
                "en emisión" | "ongoing" => 1,
                "finalizado" | "completed" => 2,
                "en pausa" | "hiatus" => 6,
                "cancelado" | "cancelled" => 5,
                _ => 0,
            };
            m.description = doc
                .select(&css("#syn")?)
                .next()
                .map(|e| e.text().collect::<String>().trim().to_owned())
                .filter(|s| !s.is_empty());
            let mut genres = Vec::new();
            if let Some(t) = get("Tipo")? {
                m.original_language =
                    ext_common::metadata::comic_type_language(&t).map(str::to_owned);
                genres.push(t);
            }
            genres.extend(
                doc.select(&css("a[href*=\"biblioteca?genre=\"]")?)
                    .map(text),
            );
            m.genres = genres;
            m.initialized = true;
        }
        if fetch {
            let mut url = Url::parse(&format!("{BASE}{}", m.url))
                .map_err(|e| SourceError::Other(e.to_string()))?;
            url.query_pairs_mut()
                .append_pair("order", "desc")
                .append_pair("page", "1");
            let max = {
                let (doc, base) = self.doc(url.as_str()).await?;
                chapters = self.chapters(&doc, &base)?;
                doc.select(&css(
                    "nav[aria-label=\"Páginas de capítulos\"] a[href*=\"page=\"]",
                )?)
                .filter_map(|e| e.attr("href"))
                .filter_map(|s| base.join(s).ok())
                .filter_map(|u| {
                    u.query_pairs()
                        .find(|(k, _)| k == "page")
                        .and_then(|(_, v)| v.parse::<i32>().ok())
                })
                .max()
                .unwrap_or(1)
            };
            for p in 2..=max {
                let mut u = url.clone();
                let pairs: Vec<_> = u
                    .query_pairs()
                    .filter(|(k, _)| k != "page")
                    .map(|(k, v)| (k.into_owned(), v.into_owned()))
                    .collect();
                u.set_query(None);
                {
                    let mut q = u.query_pairs_mut();
                    for (k, v) in pairs {
                        q.append_pair(&k, &v);
                    }
                    q.append_pair("page", &p.to_string());
                }
                let (d, b) = self.doc(u.as_str()).await?;
                chapters.extend(self.chapters(&d, &b)?);
            }
        }
        Ok(MangaUpdate {
            manga: m,
            chapters,
            related: None,
        })
    }
    async fn page_list(&self, c: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.doc(&format!("{BASE}{}", c.url)).await?;
        Ok(doc
            .select(&css("main img[data-pagina]")?)
            .enumerate()
            .map(|(i, e)| Page {
                index: i32::try_from(i).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(attr(&base, e, "src")),
                music_key: None,
            })
            .collect())
    }
    async fn urls(
        &self,
        m: Option<&SManga>,
        c: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            m.map(|m| format!("{BASE}{}", m.url)),
            c.iter().map(|c| Some(format!("{BASE}{}", c.url))).collect(),
        ))
    }
    async fn set_preference(
        &self,
        _: usize,
        _: ext_common::api::PrefValue,
    ) -> Result<Vec<ext_common::api::Preference>, SourceError> {
        Ok(Vec::new())
    }
    async fn image_url(&self, p: &Page) -> Result<String, SourceError> {
        p.image_url.clone().ok_or(SourceError::Unsupported)
    }
    async fn fetch_thumbnail(&self, url: &str) -> Result<ext_common::api::Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
    async fn fetch_image(
        &self,
        p: &Page,
        progress: Option<tokio::sync::mpsc::Sender<i32>>,
    ) -> Result<ext_common::api::Fetched, SourceError> {
        let f = self.fetch_thumbnail(&self.image_url(p).await?).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(f)
    }
}
#[test]
fn dates() {
    assert_eq!(date("02/01/1970", 0), 61_200_000);
    assert_eq!(date("hace 2 horas", 10_000_000), 2_800_000);
}

#[cfg(test)]
#[tokio::test]
async fn genres_appear_on_reset() {
    let tape =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/orckumangas/es/tape");
    let source = OrckuMangas::new("es", Net::Tape(tape), Arc::new(|| 0));
    assert!(matches!(
        source.filters().await.unwrap().last(),
        Some(Filter::Header { .. })
    ));
    let filters = source.filters().await.unwrap();
    assert!(
        matches!(filters.get(1).unwrap(), Filter::Select {name,values,..} if name=="Género" && values.len()>1)
    );
}
