mod html;
mod markdown;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use unicode_general_category::{GeneralCategory, get_general_category};
use unicode_normalization::UnicodeNormalization;
use url::Url;

use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector, strip_domain};
use crate::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://locorabia.myportfolio.com";
const GALLERIES: &[(&str, &str); 4] = &[
    ("Series", "work"),
    ("Completas", "completas"),
    ("Infanto juveniles", "viernes-a-capa-y-espada"),
    ("Manga", "manga"),
];

static STATUS_REGEX: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"^(LUNES|MARTES|MIÉRCOLES|JUEVES|VIERNES|SÁBADOS?|DOMINGOS?|COMPLETA|PAUSADA):\s*")
        .ok()
});
static MODULE_TIME_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^m([0-9a-f]{8})").ok());

pub struct LocoRabiaZine {
    info: SourceInfo,
    net: Net,
}

struct Part {
    id: String,
    date: i64,
    images: Vec<String>,
}

impl LocoRabiaZine {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 1_864_828_683_788_496_159,
                name: "Loco Rabia Zine".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Loco Rabia Zine ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn get_gallery(&self, path: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(page_url(path)?).await?;
        Ok(MangasPage {
            mangas: gallery_mangas(&doc, &base)?,
            has_next_page: false,
        })
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn page_url(slug: &str) -> Result<String, SourceError> {
    let mut url = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    url.path_segments_mut()
        .map_err(|()| SourceError::Other("invalid base url".to_owned()))?
        .push(slug);
    Ok(url.to_string())
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE_URL}{}", manga.url)
}

fn chapter_project_url(chapter: &SChapter) -> Result<String, SourceError> {
    let slug = chapter
        .url
        .rsplit_once('/')
        .map_or(chapter.url.as_str(), |(rest, _)| rest)
        .trim_start_matches('/');
    page_url(slug)
}

fn without_status(name: &str) -> String {
    STATUS_REGEX.as_ref().map_or_else(
        || name.to_owned(),
        |regex| regex.replace(name, "").into_owned(),
    )
}

fn normalized(text: &str) -> String {
    text.to_lowercase()
        .nfd()
        .filter(|ch| get_general_category(*ch) != GeneralCategory::NonspacingMark)
        .collect()
}

fn gallery_mangas(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let covers = parse_selector("section.project-covers a.project-cover")?;
    let title_selector = parse_selector(".title")?;
    let image_selector = parse_selector("img.cover__img")?;
    let mut mangas = Vec::new();
    for cover in doc.select(&covers) {
        let title = cover
            .select(&title_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing gallery cover title".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, cover, "href")),
            title: Some(without_status(&jsoup_text(title))),
            thumbnail_url: cover
                .select(&image_selector)
                .next()
                .map(|image| abs_url(base, image, "data-src")),
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn image_file_id(url: &str) -> String {
    Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.path_segments()?.next_back().map(str::to_owned))
        .map_or_else(String::new, |name| {
            name.split('.').next().unwrap_or_default().to_owned()
        })
}

fn parse_date(id: &str) -> i64 {
    MODULE_TIME_REGEX
        .as_ref()
        .and_then(|regex| regex.captures(id))
        .and_then(|captures| captures.get(1))
        .and_then(|hex| u64::from_str_radix(hex.as_str(), 16).ok())
        .map_or(0, |seconds| {
            i64::try_from(seconds.saturating_mul(1000)).unwrap_or(i64::MAX)
        })
}

fn parts(doc: &Html, base: &Url) -> Result<Vec<Part>, SourceError> {
    let modules = parse_selector("#project-modules > .project-module:not(.project-module-text)")?;
    let images_selector = parse_selector(".js-lightbox[data-src], img.grid__item-image[data-src]")?;
    let mut parts = Vec::new();
    for module in doc.select(&modules) {
        let images: Vec<String> = module
            .select(&images_selector)
            .map(|image| abs_url(base, image, "data-src"))
            .collect();
        if images.is_empty() {
            continue;
        }
        let id_attr = module.attr("data-id").unwrap_or_default();
        let id = if id_attr.is_empty() {
            image_file_id(
                images
                    .first()
                    .ok_or_else(|| SourceError::Other("invalid images index".to_owned()))?,
            )
        } else {
            id_attr.to_owned()
        };
        parts.push(Part {
            date: parse_date(&id),
            id,
            images,
        });
    }
    Ok(parts)
}

fn has_class(element: ElementRef<'_>, class: &str) -> bool {
    element.value().classes().any(|name| name == class)
}

fn status_of(name: &str) -> i32 {
    let status = STATUS_REGEX
        .as_ref()
        .and_then(|regex| regex.captures(name))
        .and_then(|captures| captures.get(1))
        .map(|value| value.as_str().to_owned());
    match status.as_deref() {
        None => 0,
        Some("COMPLETA") => 2,
        Some("PAUSADA") => 6,
        Some(_) => 1,
    }
}

fn set_details(manga: &mut SManga, doc: &Html, base: &Url) -> Result<(), SourceError> {
    let title = doc
        .select(&parse_selector("header.page-header h1.title")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let name = jsoup_text(title);
    manga.title = Some(without_status(&name));
    manga.status = status_of(&name);
    manga.update_strategy = if manga.status == 2 {
        UpdateStrategy::OnlyFetchOnce
    } else {
        UpdateStrategy::AlwaysUpdate
    };
    let intro_selector = parse_selector("#project-modules > .project-module")?;
    let intro = doc
        .select(&intro_selector)
        .next()
        .filter(|module| has_class(*module, "project-module-text"));
    let intro_text = match intro {
        Some(module) => module.select(&parse_selector(".rich-text")?).next(),
        None => None,
    };
    let description_element = doc
        .select(&parse_selector("header.page-header p.description")?)
        .next();
    let mut description = MarkdownDescription::default();
    description.description_html(description_element, base);
    description.description_html(intro_text, base);
    manga.description = description.build();
    Ok(())
}

fn chapter_list(manga: &SManga, doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters: Vec<SChapter> = parts(doc, base)?
        .into_iter()
        .enumerate()
        .map(|(index, part)| SChapter {
            url: format!("{}/{}", manga.url, part.id),
            name: format!("Parte {}", index + 1),
            date_upload: part.date,
            ..SChapter::default()
        })
        .collect();
    chapters.reverse();
    Ok(chapters)
}

#[async_trait]
impl Source for LocoRabiaZine {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "La búsqueda se hace en los títulos de la galería elegida".to_owned(),
            },
            Filter::Select {
                name: "Galería".to_owned(),
                values: GALLERIES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.get_gallery(GALLERIES[0].1).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let terms = normalized(query.trim());
        let state = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(0);
        let path = GALLERIES
            .get(state)
            .map_or(GALLERIES[0].1, |(_, path)| *path);
        let gallery = self.get_gallery(path).await?;
        let mangas = gallery
            .mangas
            .into_iter()
            .filter(|manga| normalized(manga.title.as_deref().unwrap_or_default()).contains(&terms))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(manga_url(&manga)).await?;
        set_details(&mut manga, &doc, &base)?;
        let chapters = chapter_list(&manga, &doc, &base)?;
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| chapter_project_url(chapter).map(Some))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(chapter_project_url(chapter)?).await?;
        let id = chapter.url.rsplit('/').next().unwrap_or_default();
        let images = parts(&doc, &base)?
            .into_iter()
            .find(|part| part.id == id)
            .map_or_default(|part| part.images);
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_urls_join_one_path_segment() {
        assert_eq!(
            page_url("work").as_deref(),
            Ok("https://locorabia.myportfolio.com/work")
        );
        assert_eq!(
            page_url("viernes-a-capa-y-espada").as_deref(),
            Ok("https://locorabia.myportfolio.com/viernes-a-capa-y-espada")
        );
    }

    #[test]
    fn chapter_urls_point_back_to_their_project() {
        let chapter = SChapter {
            url: "/preventas-novedades/m653c4b04c6f6b080d68612d7ed198a1b05801dde1b636b863193f"
                .to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            chapter_project_url(&chapter).as_deref(),
            Ok("https://locorabia.myportfolio.com/preventas-novedades")
        );
    }

    #[test]
    fn status_prefixes_are_stripped_and_classified() {
        assert_eq!(without_status("LUNES: Ente las nubes"), "Ente las nubes");
        assert_eq!(
            without_status("SÁBADOS: The Peques | Maia Magagnini"),
            "The Peques | Maia Magagnini"
        );
        assert_eq!(
            without_status("Novedades de la editorial"),
            "Novedades de la editorial"
        );
        assert_eq!(status_of("COMPLETA: Algo"), 2);
        assert_eq!(status_of("PAUSADA: Algo"), 6);
        assert_eq!(status_of("MIÉRCOLES: Algo"), 1);
        assert_eq!(status_of("Sin prefijo"), 0);
    }

    #[test]
    fn search_text_ignores_case_and_accents() {
        assert_eq!(normalized("  Señales de VIDA "), "  senales de vida ");
        assert!(normalized("Señales de vida").contains(&normalized("senales")));
    }

    #[test]
    fn module_times_come_from_the_hex_id() {
        assert_eq!(parse_date("m00000010abc"), 16_000);
        assert_eq!(parse_date("mffffffff"), 4_294_967_295_000);
        assert_eq!(parse_date("c8e554ab-c512-4c8e-8729-a4d148b091ca"), 0);
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
