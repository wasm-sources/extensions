#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod html;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::parse_relative_date;
use crate::html::{
    abs_url, doc_base_url, elements_text, form_encode, jsoup_text, own_text, selector, strip_domain,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://raventard.xyz";
const SOURCE_ID: i64 = 698_913_079_501_532_785;
const FILTER_HEADER: &str =
    "Limpie la barra de búsqueda y haga click en 'Filtrar' para mostrar todas las series.";

static JSON_PROJECT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"proyectos\s*=\s*(\[[\s\S]+?])\s*;").ok());

#[derive(Deserialize)]
struct Project {
    nombre: String,
    slug: String,
    portada: String,
}

pub struct RavenManga {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl RavenManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "RavenManga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("RavenManga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base))
    }

    async fn home_figures(&self, css: &str) -> Result<Vec<SManga>, SourceError> {
        let (document, base) = self.get_doc(&format!("{BASE_URL}/")).await?;
        document
            .select(&selector(css)?)
            .map(|figure| figure_to_manga(figure, &base))
            .collect()
    }

    async fn parse_search(&self, query: &str) -> Result<Vec<SManga>, SourceError> {
        let (document, _base) = self.get_doc(&format!("{BASE_URL}/comics")).await?;
        Ok(parse_project_list(&document.html(), query))
    }

    pub async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().into_iter().flatten().collect();
        if segments.len() != 2
            || *segments.first().ok_or(SourceError::NotFound)? != "sr2"
            || segments.get(1).ok_or(SourceError::NotFound)?.is_empty()
        {
            return Ok(None);
        }
        let (document, _) = self.get_doc(url.as_str()).await?;
        let mut manga = parse_details(&document)?;
        manga.url = strip_domain(url.as_str());
        Ok(Some(manga))
    }
}

fn figure_to_manga(figure: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let images = selector("img")?;
    let captions = selector("figcaption")?;
    let links = selector("a")?;
    let thumbnail = figure
        .select(&images)
        .next()
        .map(|image| abs_url(base, image, "src"));
    Ok(SManga {
        thumbnail_url: thumbnail,
        title: Some(
            figure
                .select(&captions)
                .next()
                .map_or_else(String::new, jsoup_text),
        ),
        url: figure
            .select(&links)
            .next()
            .and_then(|link| link.attr("href"))
            .map_or_else(String::new, strip_domain),
        ..SManga::default()
    })
}

fn parse_project_list(document_html: &str, query: &str) -> Vec<SManga> {
    let Some(found) = JSON_PROJECT_RE
        .as_ref()
        .and_then(|regex| regex.captures(document_html))
        .and_then(|captures| captures.get(1))
    else {
        return Vec::new();
    };
    let Ok(projects) = serde_json::from_str::<Vec<Project>>(found.as_str()) else {
        return Vec::new();
    };
    let query = query.to_lowercase();
    projects
        .iter()
        .filter(|project| project.nombre.to_lowercase().contains(&query))
        .map(|project| SManga {
            title: Some(project.nombre.clone()),
            thumbnail_url: Some(project.portada.clone()),
            url: format!("/sr2/{}", project.slug),
            ..SManga::default()
        })
        .collect()
}

fn parse_details(document: &Html) -> Result<SManga, SourceError> {
    let mut manga = SManga {
        initialized: true,
        ..SManga::default()
    };
    if let Some(main) = document.select(&selector("main.wrap-project")?).next() {
        manga.title = main.attr("data-project").map(str::to_owned);
    }
    manga.thumbnail_url = document
        .select(&selector("#coverProject")?)
        .next()
        .and_then(|cover| cover.attr("src"))
        .map(str::to_owned);
    if let Some(container) = document
        .select(&selector("section#section-sinopsis")?)
        .next()
    {
        manga.description = Some(elements_text(container.select(&selector("p")?)));
        manga.genre = Some(genres(container)?);
    }
    Ok(manga)
}

fn genres(container: ElementRef<'_>) -> Result<String, SourceError> {
    let blocks = selector("div.flex")?;
    let spans = selector("div > a > span")?;
    let mut names = Vec::new();
    for block in container.select(&blocks) {
        let labelled = block.children().filter_map(ElementRef::wrap).any(|child| {
            child.value().name() == "div" && own_text(child).to_lowercase().contains("géneros")
        });
        if !labelled {
            continue;
        }
        for span in block.select(&spans) {
            names.push(jsoup_text(span));
        }
    }
    Ok(names.join(", "))
}

fn parse_chapters(document: &Html, now_ms: i64) -> Result<Vec<SChapter>, SourceError> {
    document
        .select(&selector("section#section-list-cap div.grid > a")?)
        .map(|element| {
            let date = element
                .select(&selector("time")?)
                .next()
                .map_or(0, |time| parse_relative_date(&jsoup_text(time), now_ms));
            Ok(SChapter {
                url: element.attr("href").map_or_else(String::new, strip_domain),
                name: element
                    .select(&selector("div#name")?)
                    .next()
                    .map_or_else(String::new, jsoup_text),
                date_upload: date,
                ..SChapter::default()
            })
        })
        .collect()
}

fn redirect_body(form: ElementRef<'_>) -> Result<Vec<u8>, SourceError> {
    let input_selector = selector("input")?;
    let mut body = String::new();
    for (index, input) in form.select(&input_selector).enumerate() {
        if index > 0 {
            body.push('&');
        }
        body.push_str(&form_encode(input.attr("name").unwrap_or_default()));
        body.push('=');
        body.push_str(&form_encode(input.attr("value").unwrap_or_default()));
    }
    Ok(body.into_bytes())
}

enum PagePlan {
    Redirect { action: String, body: Vec<u8> },
    Pages(Vec<Page>),
}

fn plan_pages(document: &Html, base: &Url) -> Result<PagePlan, SourceError> {
    if let Some(form) = document
        .select(&selector("form#redirectForm[method=post]")?)
        .next()
    {
        return Ok(PagePlan::Redirect {
            action: abs_url(base, form, "action"),
            body: redirect_body(form)?,
        });
    }
    Ok(PagePlan::Pages(collect_pages(document, base)?))
}

fn collect_pages(document: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    Ok(document
        .select(&selector(
            "main.contenedor-imagen > section img[src], main > img[src]",
        )?)
        .enumerate()
        .map(|(index, image)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_url(base, image, "src").trim().to_owned()),
            music_key: None,
        })
        .collect())
}

#[async_trait]
impl Source for RavenManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: FILTER_HEADER.to_owned(),
        }])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mangas = self
            .home_figures("div#div-diario figure, div#div-semanal figure, div#div-mensual figure")
            .await?;
        let mut seen = HashSet::new();
        let mangas = mangas
            .into_iter()
            .filter(|manga| seen.insert(manga.url.clone()))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: self
                .home_figures("section.flex > div.grid > figure")
                .await?,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.is_empty() && query.encode_utf16().count() < 2 {
            return Err(SourceError::Other(
                "La búsqueda debe tener al menos 2 caracteres".to_owned(),
            ));
        }
        if !query.is_empty() {
            return Ok(MangasPage {
                mangas: self.parse_search(query).await?,
                has_next_page: false,
            });
        }
        let (document, base) = self
            .get_doc(&format!("{BASE_URL}/comics?page={page}"))
            .await?;
        let mangas = document
            .select(&selector("section.flex > div.grid > figure")?)
            .map(|figure| figure_to_manga(figure, &base))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: document
                .select(&selector("nav > ul.pagination > li > a[rel=next]")?)
                .next()
                .is_some(),
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, _) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        Ok(MangaUpdate {
            manga: parse_details(&document)?,
            chapters: parse_chapters(&document, (self.now)())?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = format!("{BASE_URL}{}", chapter.url);
        let plan = {
            let (document, base) = self.get_doc(&chapter_url).await?;
            plan_pages(&document, &base)?
        };
        match plan {
            PagePlan::Pages(pages) => Ok(pages),
            PagePlan::Redirect { action, body } => {
                let request = Request::post(action, body)
                    .header("Content-Type", "application/x-www-form-urlencoded")
                    .header("Referer", chapter_url);
                let response = self.net.send(request).await?.success()?;
                let document = Html::parse_document(&response.text());
                let base = doc_base_url(&document, &response.url)?;
                collect_pages(&document, &base)
            }
        }
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_lists_filter_by_title_case_insensitively() {
        let html = r#"<script>const proyectos = [{"nombre":"PLAYER","slug":"player","portada":"https:\/\/x\/a.png"},{"nombre":"Otro","slug":"otro","portada":"https:\/\/x\/b.png"}];</script>"#;
        let mangas = parse_project_list(html, "play");
        assert_eq!(mangas.len(), 1);
        assert_eq!(mangas.first().unwrap().url, "/sr2/player");
        assert_eq!(mangas.first().unwrap().title.as_deref(), Some("PLAYER"));
    }

    #[test]
    fn broken_project_lists_are_empty() {
        assert_eq!(
            parse_project_list("<script>const proyectos = [oops];</script>", "x").len(),
            0
        );
        assert_eq!(parse_project_list("<html></html>", "x").len(), 0);
    }
}
