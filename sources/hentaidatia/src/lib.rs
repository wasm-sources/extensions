#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentaidatia.com";
const SOURCE_ID: i64 = 4_905_141_450_496_874_891;

static SIZE_SUFFIX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"-\d+x\d+(\.[\w]+)$").ok());

pub struct HentaiDaTia {
    info: SourceInfo,
    net: Net,
}

impl HentaiDaTia {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Hentai da Tia".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Hentai da Tia ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base))
    }

    async fn fetch_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_document(url).await?;
        let lists = selector(".lista")?;
        let cards = selector(".thumb-conteudo > a[href]")?;
        let next = selector("ul.paginacao li.next")?;
        let mangas = document
            .select(&lists)
            .next_back()
            .into_iter()
            .flat_map(|list| list.select(&cards))
            .map(|card| card_manga(card, &base))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: document.select(&next).next().is_some(),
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split(|c: char| c.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split(|c: char| c.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn doc_base_url(document: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(base_sel) = Selector::parse("base[href]")
        && let Some(base) = document.select(&base_sel).next()
        && let Some(href) = base.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn resolve_url(base: &Url, value: &str) -> String {
    if value.starts_with("//") {
        return format!("{}:{value}", base.scheme());
    }
    base.join(value).map_or_default(Into::into)
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => resolve_url(base, value),
        _ => String::new(),
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

fn escape_markdown(text: &str) -> String {
    let indented = text
        .lines()
        .map(|line| line.trim_start_matches([' ', '\t']))
        .collect::<Vec<_>>()
        .join("\n");
    let mut escaped = String::new();
    for ch in indented.chars() {
        if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

struct MarkdownDescription {
    sections: Vec<String>,
    last_inline: bool,
}

impl MarkdownDescription {
    fn new() -> Self {
        Self {
            sections: Vec::new(),
            last_inline: false,
        }
    }

    fn add(&mut self, section: Option<String>) {
        let Some(section) = section.filter(|section| !section.trim().is_empty()) else {
            return;
        };
        self.sections.push(section);
        self.last_inline = false;
    }

    fn add_inline(&mut self, text: Option<String>) {
        let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
            return;
        };
        if self.last_inline {
            if let Some(last) = self.sections.last_mut() {
                last.push_str(" · ");
                last.push_str(&text);
            }
        } else {
            self.sections.push(text);
        }
        self.last_inline = true;
    }

    fn description(&mut self, element: Option<ElementRef<'_>>) {
        self.add(
            element
                .map(jsoup_text)
                .map(|text| escape_markdown(text.trim())),
        );
    }

    fn field(&mut self, label: &str, value: Option<&str>) {
        let value = value.map(str::trim).filter(|value| !value.is_empty());
        self.add_inline(
            value
                .map(|value| format!("**{}:** {}", escape_markdown(label), escape_markdown(value))),
        );
    }

    fn build(self) -> Option<String> {
        (!self.sections.is_empty()).then(|| self.sections.join("\n\n"))
    }
}

fn original_image_url(base: &Url, image: ElementRef<'_>) -> String {
    let srcset = image
        .attr("data-srcset")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| image.attr("srcset"));
    if let Some(srcset) = srcset {
        let best = srcset
            .split(',')
            .map(|entry| entry.trim().split(' ').collect::<Vec<_>>())
            .filter(|parts| parts.len() == 2)
            .max_by_key(|parts| {
                parts
                    .get(1)
                    .and_then(|width| width.strip_suffix('w'))
                    .and_then(|width| width.parse::<i64>().ok())
                    .unwrap_or(0)
            })
            .and_then(|parts| parts.first().copied())
            .unwrap_or_default();
        if !best.is_empty() {
            return best.to_owned();
        }
    }
    let data = image
        .attr("data-src")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map_or_else(
            || abs_url(base, image, "src"),
            |value| resolve_url(base, value),
        );
    SIZE_SUFFIX.as_ref().map_or_else(
        || data.clone(),
        |regex| regex.replace_all(&data, "$1").into_owned(),
    )
}

fn card_manga(card: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let title = card
        .select(&selector(".thumb-titulo")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing .thumb-titulo".to_owned()))?;
    let thumbnail_url = card
        .select(&selector("img")?)
        .next()
        .map(|image| original_image_url(base, image));
    Ok(SManga {
        url: strip_domain(&abs_url(base, card, "href")),
        title: Some(title),
        thumbnail_url,
        ..SManga::default()
    })
}

fn post_item(document: &Html, label: &str) -> Result<Vec<String>, SourceError> {
    let items = selector("ul.post-itens > li")?;
    let strong = selector("strong")?;
    let links = selector("a")?;
    Ok(document
        .select(&items)
        .find(|item| {
            item.select(&strong)
                .next()
                .is_some_and(|strong| jsoup_text(strong).starts_with(label))
        })
        .map_or_else(Vec::new, |item| {
            item.select(&links).map(jsoup_text).collect::<Vec<_>>()
        }))
}

fn original_title(document: &Html) -> Result<Option<String>, SourceError> {
    let items = selector("ul.post-itens > li")?;
    let strong = selector("strong")?;
    Ok(document
        .select(&items)
        .find(|item| {
            item.select(&strong)
                .next()
                .is_some_and(|strong| jsoup_text(strong).starts_with("Título Original"))
        })
        .map(own_text)
        .map(|text| text.trim().to_owned()))
}

fn apply_details(manga: &mut SManga, document: &Html, base: &Url) -> Result<(), SourceError> {
    let title = document
        .select(&selector("h1.post-titulo")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing h1.post-titulo".to_owned()))?;
    manga.title = Some(title);
    manga.thumbnail_url = document
        .select(&selector(".post-capa img")?)
        .next()
        .map(|image| original_image_url(base, image));
    let author = post_item(document, "Autor")?.join(", ");
    manga.author = (!author.is_empty()).then_some(author);
    let mut genre = post_item(document, "Categorias")?;
    genre.extend(post_item(document, "Tags")?);
    let genre = genre.join(", ");
    manga.genre = (!genre.is_empty()).then_some(genre);
    let mut description = MarkdownDescription::new();
    description.description(document.select(&selector(".post-texto > p")?).next());
    let original = original_title(document)?;
    description.field("Título original", original.as_deref());
    let parody = post_item(document, "Paródia")?.join(", ");
    description.field("Paródia", Some(&parody));
    let translator = post_item(document, "Tradutor")?.join(", ");
    description.field("Tradutor", Some(&translator));
    manga.alt_titles = original.into_iter().collect();
    manga.extra_info = [("Paródia", Some(parody)), ("Tradutor", Some(translator))]
        .into_iter()
        .filter_map(|(label, value)| {
            Some(ext_common::api::ExtraInfo {
                label: label.into(),
                value: value.filter(|v| !v.trim().is_empty())?,
            })
        })
        .collect();
    manga.description = description.build();
    manga.status = 2;
    manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
    manga.initialized = true;
    Ok(())
}

fn parse_chapters(manga: &SManga, document: &Html) -> Result<Vec<SChapter>, SourceError> {
    let published = document
        .select(&selector("meta[property='article:published_time']")?)
        .next()
        .and_then(|meta| meta.attr("content"))
        .and_then(|value| DateTime::parse_from_rfc3339(value.trim()).ok())
        .map_or(0, |date| date.timestamp_millis());
    Ok(vec![SChapter {
        url: manga.url.clone(),
        name: "Capítulo único".to_owned(),
        date_upload: published,
        ..SChapter::default()
    }])
}

#[must_use]
pub fn encode_query_component(value: &str) -> String {
    let mut out = String::new();
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(*byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

#[must_use]
pub fn list_url(page: i32, path: &str) -> String {
    if page > 1 {
        format!("{BASE_URL}/{path}page/{page}/")
    } else {
        format!("{BASE_URL}/{path}")
    }
}

#[must_use]
pub fn search_url(page: i32, query: &str) -> String {
    let base = list_url(page, "");
    if query.trim().is_empty() {
        base
    } else {
        format!("{base}?s={}", encode_query_component(query.trim()))
    }
}

#[async_trait]
impl Source for HentaiDaTia {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: "Toque em 'Redefinir' para carregar os filtros".to_owned(),
        }])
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
        let (document, base) = self.get_document(&format!("{BASE_URL}/")).await?;
        let lists = selector(".lista")?;
        let titles = selector("h2")?;
        let cards = selector(".thumb-conteudo > a[href]")?;
        let mut mangas = Vec::new();
        for list in document.select(&lists) {
            let popular = list
                .select(&titles)
                .any(|title| jsoup_text(title).to_lowercase().contains("populares"));
            if popular {
                for card in list.select(&cards) {
                    mangas.push(card_manga(card, &base)?);
                }
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list(&list_url(page, "")).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.fetch_list(&search_url(page, query)).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_document(&Self::manga_url(&manga)).await?;
        let mut details = SManga::default();
        details.url.clone_from(&manga.url);
        apply_details(&mut details, &document, &base)?;
        let chapters = parse_chapters(&manga, &document)?;
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self.get_document(&Self::chapter_url(chapter)).await?;
        Ok(document
            .select(&selector("ul.post-fotos img")?)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(original_image_url(&base, image)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))?;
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
    fn list_and_search_urls_follow_the_page_parameter() {
        assert_eq!(list_url(1, ""), "https://hentaidatia.com/");
        assert_eq!(list_url(2, ""), "https://hentaidatia.com/page/2/");
        assert_eq!(search_url(1, "love"), "https://hentaidatia.com/?s=love");
        assert_eq!(
            search_url(2, "a b"),
            "https://hentaidatia.com/page/2/?s=a%20b"
        );
    }

    #[test]
    fn size_suffixes_are_removed_before_the_extension() {
        let regex = SIZE_SUFFIX.as_ref().expect("regex");
        assert_eq!(
            regex
                .replace_all("https://x/a-001-360x500.webp", "$1")
                .into_owned(),
            "https://x/a-001.webp"
        );
        assert_eq!(
            regex.replace_all("https://x/a-001.webp", "$1").into_owned(),
            "https://x/a-001.webp"
        );
    }

    #[test]
    fn fields_merge_on_one_line_but_stay_apart_from_descriptions() {
        let mut description = MarkdownDescription::new();
        description.add(Some("A [plot]".to_owned()));
        description.field("Paródia", Some("Original"));
        description.field("Tradutor", Some("HQ"));
        assert_eq!(
            description.build().as_deref(),
            Some("A [plot]\n\n**Paródia:** Original · **Tradutor:** HQ")
        );
    }

    #[test]
    fn images_pick_the_widest_srcset_entry() {
        let document = Html::parse_document(
            "<img data-srcset='/a-211x300.webp 211w, /a.webp 1280w' data-src='/a-211x300.webp' src='/a-211x300.webp'>",
        );
        let image = document
            .select(&Selector::parse("img").expect("selector"))
            .next()
            .expect("image");
        let base = Url::parse("https://hentaidatia.com/post/").expect("url");
        assert_eq!(original_image_url(&base, image), "/a.webp");
    }
}
