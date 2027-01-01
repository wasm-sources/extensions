#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::NaiveDateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::form_urlencoded;

use crate::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://superecchi.com";
const SOURCE_ID: i64 = 3_268_085_364_816_772_879;
const LISTING_SELECTOR: &str = ".gallery-content > div.cg, .gallery-content > div.dj, .gallery-content > div.manga, .gallery-content > div.hq, .gallery-content > div.anime, .gallery-content > div.acg";

static SUGGESTION_KIND_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\(([^)]+)\)$").ok());

static DATE_FORMAT: &str = "%d/%m/%Y %H:%M";

pub struct SuperEcchi {
    info: SourceInfo,
    net: Net,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;
    for character in raw.chars() {
        if matches!(character, ' ' | '\t' | '\n' | '\r' | '\x0C' | '\u{00A0}') {
            pending_space = true;
        } else if !matches!(character, '\u{200B}' | '\u{2060}' | '\u{FEFF}') {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.push(character);
        }
    }
    out
}

fn attr_or_null(element: Option<ElementRef<'_>>, attribute: &str) -> Option<String> {
    element
        .and_then(|element| element.attr(attribute))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| resolve_url(BASE_URL, value))
}

fn text_or_null(element: Option<ElementRef<'_>>) -> Option<String> {
    element.map(text).filter(|value| !value.is_empty())
}

fn split_origin(url: &str) -> (&str, &str) {
    url.find("://").map_or(("", url), |scheme| {
        let host_start = scheme + 3;
        let end = url[host_start..]
            .find('/')
            .map_or(url.len(), |slash| host_start + slash);
        (&url[..end], &url[end..])
    })
}

fn normalise_path(path: &str) -> String {
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    let mut out = format!("/{}", segments.join("/"));
    if path.ends_with('/') && !out.ends_with('/') {
        out.push('/');
    }
    out
}

fn resolve_url(base: &str, relative: &str) -> String {
    if relative.contains("://") {
        return relative.to_owned();
    }
    let (origin, base_path) = split_origin(base);
    let base_path = base_path.split('?').next().unwrap_or_default();
    if relative.starts_with('/') {
        return format!("{origin}{}", normalise_path(relative));
    }
    let directory = base_path
        .rfind('/')
        .map_or("/", |slash| &base_path[..=slash]);
    format!(
        "{origin}{}",
        normalise_path(&format!("{directory}{relative}"))
    )
}

impl SuperEcchi {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Super Ecchi".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Super Ecchi ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/{}", chapter.url)
    }

    async fn get_doc(&self, url: String) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(Html::parse_document(&response.text()))
    }

    fn parse_listing_entry(element: ElementRef<'_>) -> Result<SManga, SourceError> {
        let link = element
            .select(&selector("h2 a.titulo-linhas")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing listing link".to_owned()))?;
        let url = link.attr("href").unwrap_or_default().to_owned();
        let title = text(link);
        if title.is_empty() {
            return Err(SourceError::Other(format!("Empty title for entry: {url}")));
        }
        Ok(SManga {
            url,
            title: Some(title),
            thumbnail_url: attr_or_null(element.select(&selector(".dj-img1 img")?).next(), "src"),
            author: detail_field(element, "Autor")?,
            genre: tags(element)?,
            ..SManga::default()
        })
    }

    async fn suggestion_results(&self, suggestion: &str) -> Result<Vec<SManga>, SourceError> {
        let Some(kind) = SUGGESTION_KIND_RE
            .as_ref()
            .and_then(|re| re.captures(suggestion))
            .and_then(|captures| captures.get(1))
            .map(|kind| kind.as_str().to_owned())
        else {
            return Ok(Vec::new());
        };
        let name = suggestion
            .rsplit_once(" (")
            .map_or(suggestion, |(name, _)| name)
            .trim();
        if name.is_empty() {
            return Ok(Vec::new());
        }
        let seo = nome_seo(name);
        let url = match kind.as_str() {
            "capitulo" => {
                return Ok(vec![SManga {
                    url: format!("livro.php?t={seo}-1"),
                    title: Some(name.to_owned()),
                    ..SManga::default()
                }]);
            }
            "tag" => format!("{BASE_URL}/tag.php?tag={seo}"),
            "serie" => format!("{BASE_URL}/serie.php?serie={seo}"),
            "autor" => format!("{BASE_URL}/autor.php?autor={seo}"),
            "personagem" => format!("{BASE_URL}/personagem.php?personagem={seo}"),
            "tipo" => format!("{BASE_URL}/tipo.php?tipo={seo}"),
            _ => return Ok(Vec::new()),
        };
        self.fetch_listing_entries(url).await
    }

    async fn fetch_listing_entries(&self, url: String) -> Result<Vec<SManga>, SourceError> {
        let doc = self.get_doc(url).await?;
        let sel = selector(LISTING_SELECTOR)?;
        doc.select(&sel)
            .map(|element| Self::parse_listing_entry(element))
            .collect()
    }
}

fn nome_seo(name: &str) -> String {
    name.replace('-', "*").replace(' ', "-")
}

fn detail_field(element: ElementRef<'_>, label: &str) -> Result<Option<String>, SourceError> {
    let row_sel = selector("table.dj-desc tr")?;
    let cell_sel = selector("td")?;
    let row = element.select(&row_sel).find(|row| {
        row.select(&cell_sel)
            .next()
            .map(text)
            .is_some_and(|value| value.eq_ignore_ascii_case(label))
    });
    let Some(row) = row else {
        return Ok(None);
    };
    Ok(text_or_null(row.select(&cell_sel).nth(1)))
}

fn tags(element: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    let sel = selector("td.relatedtags a[href^='tag.php']")?;
    let mut kept: Vec<String> = Vec::new();
    for tag in element.select(&sel) {
        let value = text(tag);
        if !value.is_empty() && !kept.contains(&value) {
            kept.push(value);
        }
    }
    if kept.is_empty() {
        Ok(None)
    } else {
        Ok(Some(kept.join(", ")))
    }
}

fn parse_date(value: Option<String>) -> i64 {
    let Some(value) = value else {
        return 0;
    };
    NaiveDateTime::parse_from_str(value.trim(), DATE_FORMAT).map_or(0, |local| {
        local.and_utc().timestamp_millis() + 3 * 3_600_000
    })
}

fn chapters(doc: &Html) -> Vec<SChapter> {
    let Ok(anchor_sel) = selector("a[href]") else {
        return Vec::new();
    };
    let Ok(date_sel) = selector(".cg-date.date") else {
        return Vec::new();
    };
    let date = parse_date(doc.select(&date_sel).next().map(text));
    let mut hrefs: Vec<String> = Vec::new();
    for anchor in doc.select(&anchor_sel) {
        let href = anchor.attr("href").unwrap_or_default();
        if href.starts_with("leitor.php?t=") && !hrefs.iter().any(|kept| kept == href) {
            hrefs.push(href.to_owned());
        }
    }
    let mut list: Vec<SChapter> = hrefs
        .into_iter()
        .filter_map(|href| {
            let slug = href
                .split_once("t=")
                .map_or(href.as_str(), |(_, slug)| slug);
            let number: f32 = slug
                .rsplit_once('-')
                .map_or(slug, |(_, number)| number)
                .parse()
                .ok()?;
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "Kotlin formats chapter_number.toInt() in the name"
            )]
            let integral = number as i32;
            Some(SChapter {
                url: href,
                name: format!("Capítulo {integral}"),
                chapter_number: number,
                scanlator: None,
                date_upload: date,
                memo: Map::new(),
                ..Default::default()
            })
        })
        .collect();
    list.sort_by(|left, right| {
        right
            .chapter_number
            .partial_cmp(&left.chapter_number)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    list
}

fn set_details(document: &Html, manga: &mut SManga) -> Result<(), SourceError> {
    let raw_title = document
        .select(&selector("h1")?)
        .next()
        .map_or_default(text);
    let raw_title = raw_title
        .strip_prefix("Album:")
        .map_or(raw_title.as_str(), str::trim)
        .trim()
        .to_owned();
    if raw_title.is_empty() {
        return Err(SourceError::Other(format!("Empty title for {}", manga.url)));
    }
    manga.title = Some(raw_title);
    let author = detail_field_for_document(document, "Autor")?;
    manga.author.clone_from(&author);
    manga.artist = author;
    let mut description = MarkdownDescription::default();
    description.description_element(
        document.select(&selector(".sinopse-completa")?).next(),
        true,
    );
    manga.description = description.build();
    manga.genre = tags_for_document(document)?;
    manga.thumbnail_url = attr_or_null(document.select(&selector(".dj-img1 img")?).next(), "src");
    manga.status = if detail_field_for_document(document, "Tipo")?
        .is_some_and(|kind| kind.to_lowercase().contains("one-shot"))
    {
        2
    } else {
        1
    };
    manga.initialized = true;
    Ok(())
}

fn detail_field_for_document(document: &Html, label: &str) -> Result<Option<String>, SourceError> {
    detail_field(document.root_element(), label)
}

fn tags_for_document(document: &Html) -> Result<Option<String>, SourceError> {
    tags(document.root_element())
}

#[async_trait]
impl Source for SuperEcchi {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let doc = self
            .get_doc(format!("{BASE_URL}/index.php?pageId={page}"))
            .await?;
        let sel = selector(LISTING_SELECTOR)?;
        let mangas = doc
            .select(&sel)
            .map(|element| Self::parse_listing_entry(element))
            .collect::<Result<Vec<_>, _>>()?;
        let next = page + 1;
        let next_sel = selector(&format!(".pagination a[href*='pageId={next}']"))?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_sel).next().is_some(),
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let body: String = form_urlencoded::Serializer::new(String::new())
            .append_pair("id", query)
            .finish();
        let response = self
            .net
            .send(
                Request::post(format!("{BASE_URL}/ajax_pesquisar.php"), body.into_bytes())
                    .header("Content-Type", "application/x-www-form-urlencoded")
                    .header("X-Requested-With", "XMLHttpRequest"),
            )
            .await?
            .success()?;
        let suggestions: Option<Vec<String>> = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid suggestions: {error}")))?;
        let mut mangas: Vec<SManga> = Vec::new();
        for suggestion in suggestions.unwrap_or_default() {
            for manga in self.suggestion_results(&suggestion).await? {
                if !mangas.iter().any(|kept| kept.url == manga.url) {
                    mangas.push(manga);
                }
            }
        }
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
        let doc = self.get_doc(Self::manga_url(&manga)).await?;
        set_details(&doc, &mut manga)?;
        let chapters = chapters(&doc);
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let doc = self.get_doc(Self::chapter_url(chapter)).await?;
        let sel = selector("#gerar_pdf img[src^='mangas/']")?;
        Ok(doc
            .select(&sel)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(
                    img.attr("src")
                        .map(str::trim)
                        .filter(|src| !src.is_empty())
                        .map_or_else(String::new, |src| resolve_url(BASE_URL, src)),
                ),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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
    fn seo_replaces_hyphens_and_spaces() {
        assert_eq!(nome_seo("Hoshizora Marine Line"), "Hoshizora-Marine-Line");
        assert_eq!(nome_seo("CL-orz 38"), "CL*orz-38");
    }

    #[test]
    fn suggestion_kinds_are_read_from_the_trailing_parentheses() {
        let kind = |value: &str| {
            SUGGESTION_KIND_RE
                .as_ref()
                .and_then(|re| re.captures(value))
                .and_then(|captures| captures.get(1))
                .map(|kind| kind.as_str().to_owned())
        };
        assert_eq!(kind("Love (serie)"), Some("serie".to_owned()));
        assert_eq!(kind("A (B) (tag)"), Some("tag".to_owned()));
        assert_eq!(kind("no kind"), None);
    }

    #[test]
    fn chapter_dates_use_the_sao_paulo_zone() {
        assert_eq!(
            parse_date(Some("23/11/2025 04:17".to_owned())),
            1_763_882_220_000
        );
        assert_eq!(parse_date(Some("not a date".to_owned())), 0);
        assert_eq!(parse_date(None), 0);
    }

    #[test]
    fn chapter_names_use_the_integral_number() {
        let html = Html::parse_document(
            "<html><body><span class='cg-date date'>01/01/2024 00:00</span>\
             <a href='leitor.php?t=slug-name-2'>a</a>\
             <a href='leitor.php?t=slug-name-2'>a</a>\
             <a href='leitor.php?t=slug-name-1'>b</a>\
             <a href='leitor.php?t=slug-name-x'>c</a></body></html>",
        );
        let list = chapters(&html);
        assert_eq!(list.len(), 2);
        assert_eq!(list.first().unwrap().name, "Capítulo 2");
        assert_eq!(list.first().unwrap().chapter_number, 2.0);
        assert_eq!(list.get(1).unwrap().chapter_number, 1.0);
    }
}
