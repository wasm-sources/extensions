#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::{Net, RateLimit, Request};
use scraper::{ElementRef, Html, Selector};
use std::sync::Arc;
use tokio::sync::mpsc::Sender;
use url::Url;

const BASE: &str = "https://astratoons.com";
const SORT: &[(&str, &str)] = &[
    ("Mais vistas", "vistas"),
    ("Atualizadas agora", "atualizadas"),
    ("Adicionadas recentemente", "novas"),
    ("Melhor nota", "nota"),
    ("Mais capítulos", "capitulos"),
    ("Título (A-Z)", "az"),
    ("Título (Z-A)", "za"),
];
const TYPES: &[(&str, &str)] = &[
    ("Todos", ""),
    ("Manhwa", "MH"),
    ("Manhua", "MU"),
    ("Webtoon", "WT"),
];
const STATUS: &[(&str, &str)] = &[
    ("Em andamento", "OG"),
    ("Completo", "CP"),
    ("Hiato", "HT"),
    ("Cancelado", "CL"),
];
const GENRES: &[(&str, &str)] = &[
    ("Artes Marciais", "artes-marciais"),
    ("Aventura", "aventura"),
    ("Ação", "acao"),
    ("Comedia", "comedia"),
    ("Crime", "crime"),
    ("Cultivo", "cultivo"),
    ("Dança", "danca"),
    ("Drama", "drama"),
    ("Ecchi", "ecchi"),
    ("Esporte", "esporte"),
    ("Fantasia", "fantasia"),
    ("Harem", "harem"),
    ("Histórico", "historico"),
    ("Isekai", "isekai"),
    ("Iskai", "iskai"),
    ("Magia", "magia"),
    ("Misterio", "misterio"),
    ("Monstros", "monstros"),
    ("Murim", "murim"),
    ("Reencarnação", "reencarnacao"),
    ("Regressão", "regressao"),
    ("Romance", "romance"),
    ("Sci-fi", "sci-fi"),
    ("Seinen", "seinen"),
    ("Shounen", "shounen"),
    ("Silence", "silence"),
    ("Slice of Life", "slice-of-life"),
    ("Sobrenatural", "sobrenatural"),
    ("Super poderes", "super-poderes"),
    ("Suspense", "suspense"),
    ("Tragédia", "tragedia"),
    ("Troca de gênero", "troca-de-genero"),
    ("Viagem no tempo", "viagem-no-tempo"),
    ("Vida cotidiana", "vida-cotidiana"),
    ("Vida escolar", "vida-escolar"),
];

pub struct Astratoons {
    info: SourceInfo,
    net: Net,
    rate: RateLimit,
}
fn css(s: &str) -> Result<Selector, SourceError> {
    Selector::parse(s).map_err(|e| SourceError::Other(e.to_string()))
}
fn text(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
fn absolute(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    el.attr(attr)
        .and_then(|s| base.join(s).ok())
        .map_or_default(Into::into)
}
fn slug(url: &Url) -> Option<String> {
    let mut parts = url.path_segments()?.filter(|s| !s.is_empty());
    let first = parts.next()?;
    let part = if first == "manga" {
        parts.next()?
    } else {
        first
    };
    Some(
        url::form_urlencoded::parse(format!("x={}", part.replace('+', "%2B")).as_bytes())
            .next()?
            .1
            .into_owned(),
    )
}
fn manga_url(manga: &SManga) -> String {
    format!(
        "{BASE}/{}/",
        manga
            .url
            .trim_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or_default()
    )
}
fn next(doc: &Html) -> Result<bool, SourceError> {
    Ok(doc
        .select(&css("nav[aria-label=Paginação] a[aria-label=Próxima]")?)
        .next()
        .is_some())
}
fn select_filter(name: &str, values: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.into(),
        values: values.iter().map(|(name, _)| (*name).into()).collect(),
        default: 0,
    }
}
fn group_filter(name: &str, values: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.into(),
        filters: values
            .iter()
            .map(|(name, _)| Filter::CheckBox {
                name: (*name).into(),
                default: false,
            })
            .collect(),
    }
}

impl Astratoons {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            net,
            rate: RateLimit::default(),
            info: SourceInfo {
                id: 551_908_063_793_499_841,
                name: "Astratoons".into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Astratoons ({})", lang.to_uppercase()),
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }
    async fn send(&self, url: String) -> Result<ext_common::Response, SourceError> {
        if !matches!(self.net, Net::Tape(_)) {
            self.rate.wait(2, 1);
        }
        self.net.send(Request::get(url)).await?.success()
    }
    async fn doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.send(url).await?;
        let base = Url::parse(&response.url).map_err(|e| SourceError::Other(e.to_string()))?;
        Ok((Html::parse_document(&response.text()), base))
    }
    async fn list(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
        forced_sort: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE}/manga/todos/"))
            .map_err(|e| SourceError::Other(e.to_string()))?;
        {
            let mut p = url.query_pairs_mut();
            p.append_pair("page", &page.to_string());
            if !query.is_empty() {
                p.append_pair("q", query);
            }
            for (position, key, values) in [(0, "ordem", SORT), (1, "tipo", TYPES)] {
                let value = if position == 0 && forced_sort.is_some() {
                    forced_sort
                } else {
                    filters
                        .iter()
                        .rev()
                        .find(|f| f.position == position)
                        .and_then(|f| f.select_state)
                        .and_then(|i| usize::try_from(i).ok())
                        .and_then(|i| values.get(i))
                        .map(|v| v.1)
                        .or_else(|| (position == 0).then_some("vistas"))
                };
                if let Some(value) = value.filter(|v| !v.is_empty()) {
                    p.append_pair(key, value);
                }
            }
            for (position, key, values) in [(2, "status", STATUS), (3, "genero", GENRES)] {
                for (index, (_, value)) in values.iter().enumerate() {
                    let selected = filters
                        .iter()
                        .rev()
                        .filter(|f| f.position == position)
                        .filter_map(|f| f.group_change.as_deref())
                        .find(|f| usize::try_from(f.position).ok() == Some(index))
                        .and_then(|f| f.check_box_state)
                        .unwrap_or(false);
                    if selected {
                        p.append_pair(key, value);
                    }
                }
            }
        }
        let (doc, base) = self.doc(url.into()).await?;
        let link = css("h2 a")?;
        let img = css("img")?;
        let mangas = doc
            .select(&css("article:has(> h2 a)")?)
            .filter_map(|el| {
                let a = el.select(&link).next()?;
                let url = base.join(a.attr("href")?).ok()?;
                Some(SManga {
                    url: slug(&url)?,
                    title: Some(text(a)),
                    thumbnail_url: el.select(&img).next().map(|i| absolute(&base, i, "src")),
                    ..SManga::default()
                })
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: next(&doc)?,
        })
    }
}

fn details(doc: &Html, base: &Url, manga: &mut SManga) -> Result<(), SourceError> {
    let missing = || SourceError::Other("java.lang.NullPointerException: null".into());
    manga.title = Some(text(doc.select(&css("h1")?).next().ok_or_else(missing)?));
    manga.thumbnail_url = doc
        .select(&css("img[alt$=Capa]")?)
        .next()
        .map(|e| absolute(base, e, "src"));
    manga.description = doc
        .select(&css("[data-sinopse-texto]")?)
        .next()
        .and_then(|synopsis| {
            let mut fragment = Html::parse_fragment(&synopsis.inner_html());
            let div = css("div").ok()?;
            let ids: Vec<_> = fragment
                .select(&div)
                .filter(|e| {
                    e.parent()
                        .and_then(ElementRef::wrap)
                        .is_some_and(|p| p.value().name() == "html")
                })
                .map(|e| e.id())
                .collect();
            for id in ids {
                if let Some(mut node) = fragment.tree.get_mut(id) {
                    node.detach();
                }
            }
            let mut md = MarkdownDescription::default();
            md.description_html(&fragment.root_element().inner_html(), base.as_str(), false);
            md.build()
        });
    let genres: Vec<_> = doc
        .select(&css("h1 ~ div a[href*='genero=']")?)
        .map(text)
        .collect();
    manga.genre = if genres.is_empty() {
        None
    } else {
        Some(genres.join(", "))
    };
    let labels: Vec<_> = doc
        .select(&css("div:has(+ h1) span.etiqueta")?)
        .map(|e| text(e).to_lowercase())
        .collect();
    manga.status = if labels.iter().any(|s| s == "em andamento" || s == "em dia") {
        1
    } else if labels.iter().any(|s| s == "completo") {
        2
    } else if labels.iter().any(|s| s == "hiato") {
        6
    } else if labels.iter().any(|s| s == "cancelado") {
        5
    } else {
        0
    };
    Ok(())
}

#[async_trait]
impl Source for Astratoons {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }
    async fn set_preference(&self, _: usize, _: PrefValue) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            select_filter("Ordenar por", SORT),
            select_filter("Tipo", TYPES),
            group_filter("Status", STATUS),
            group_filter("Gêneros", GENRES),
        ])
    }
    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, "", &[], Some("vistas")).await
    }
    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, "", &[], Some("atualizadas")).await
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
            let mut mangas = vec![];
            if url.host_str() == Some("astratoons.com")
                && let Some(slug) = slug(&url)
            {
                let mut manga = SManga {
                    url: slug,
                    title: Some(String::new()),
                    ..SManga::default()
                };
                let (doc, base) = self.doc(manga_url(&manga)).await?;
                details(&doc, &base, &mut manga)?;
                manga.initialized = true;
                mangas.push(manga);
            }
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        self.list(page, query, filters, None).await
    }
    async fn manga_update(
        &self,
        mut manga: SManga,
        _: Vec<SChapter>,
        _: bool,
        _: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = manga_url(&manga);
        let mut chapters = Vec::new();
        let mut page = 1;
        loop {
            let (doc, base) = self
                .doc(if page == 1 {
                    url.clone()
                } else {
                    format!("{url}?page={page}")
                })
                .await?;
            if page == 1 {
                details(&doc, &base, &mut manga)?;
            }
            let name = css("p.font-semibold span.truncate")?;
            let date = css("span:has(i.fa-clock)")?;
            for el in doc.select(&css("a[data-link-cap]")?) {
                let link = base
                    .join(el.attr("href").unwrap_or_default())
                    .map_err(|e| SourceError::Other(e.to_string()))?;
                let title = el.select(&name).next().ok_or_else(|| {
                    SourceError::Other("java.lang.NullPointerException: null".into())
                })?;
                let date_upload = el
                    .select(&date)
                    .next()
                    .and_then(|e| NaiveDate::parse_from_str(&text(e), "%d/%m/%Y").ok())
                    .and_then(|d| d.and_hms_opt(0, 0, 0))
                    .and_then(|d| Local.from_local_datetime(&d).earliest())
                    .map_or(0, |d| d.timestamp_millis());
                chapters.push(SChapter {
                    url: link.path().into(),
                    name: text(title),
                    date_upload,
                    chapter_number: -1.,
                    ..SChapter::default()
                });
            }
            if !next(&doc)? {
                break;
            }
            page += 1;
        }
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }
    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.doc(format!("{BASE}{}", chapter.url)).await?;
        Ok((0..)
            .zip(doc.select(&css("#leitor [data-paginas] img")?))
            .map(|(i, e)| Page {
                index: i,
                url: String::new(),
                image_url: Some(absolute(&base, e, "src")),
                music_key: None,
            })
            .collect())
    }
    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(manga_url),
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
        let result = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(result)
    }
    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.send(url.into()).await?.into_fetched())
    }
}

#[test]
fn slug_handles_series_and_chapter_urls() {
    assert_eq!(
        slug(&Url::parse("https://astratoons.com/manga/caf%C3%A9/capitulo/1/").unwrap()).as_deref(),
        Some("café")
    );
    assert_eq!(
        slug(&Url::parse("https://astratoons.com/comic/").unwrap()).as_deref(),
        Some("comic")
    );
    assert_eq!(
        slug(&Url::parse("https://astratoons.com/manga/").unwrap()),
        None
    );
}
