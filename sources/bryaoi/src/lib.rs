#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    ContentRating, Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue,
    Preference, ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
    UpdateStrategy,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::{chapter_number_string, comic_type_language};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://bryaoi.com";
const SOURCE_ID: i64 = 3_480_299_458_405_323_329;
const NOVEL_CATEGORY: &str = "-15";
const ALT_NAME_LABEL: &str = "Nome alternativo:";

pub struct BRYaoi {
    info: SourceInfo,
    net: Net,
}

impl BRYaoi {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "BR Yaoi".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("BR Yaoi ({})", lang.to_uppercase()),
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

    fn search_url(page: i32, query: &str) -> Result<Url, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/yaoi/page/{page}"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("s", query)
            .append_pair("cat", NOVEL_CATEGORY);
        Ok(url)
    }

    async fn fetch_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((Html::parse_document(&response.text()), base))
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

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base
            .join(value)
            .map_or_else(|_| String::new(), String::from),
        _ => String::new(),
    }
}

fn original_url(url: &str) -> String {
    url.replace("_178.", ".")
}

fn url_without_domain(value: &str) -> String {
    let trimmed = value.trim();
    if let Ok(url) = Url::parse(trimmed) {
        url.path().to_owned()
    } else if trimmed.starts_with('/') {
        trimmed.to_owned()
    } else {
        format!("/{trimmed}")
    }
}

fn substring_after<'a>(value: &'a str, marker: &str) -> &'a str {
    value
        .find(marker)
        .map_or(value, |index| &value[index + marker.len()..])
}

fn substring_before_last<'a>(value: &'a str, marker: &str) -> &'a str {
    value.rfind(marker).map_or(value, |index| &value[..index])
}

fn manga_title(heading: &str) -> String {
    substring_before_last(substring_after(heading, "Ler"), "Online")
        .trim()
        .to_owned()
}

fn parse_mangas(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let item_sel = selector(".listagem .item a")?;
    let title_sel = selector("h2")?;
    let img_sel = selector("img")?;
    let mut mangas = Vec::new();
    for element in doc.select(&item_sel) {
        if jsoup_text(element).contains("(Novel)") {
            continue;
        }
        let Some(heading) = element.select(&title_sel).next() else {
            continue;
        };
        let thumb = element
            .select(&img_sel)
            .next()
            .map(|img| original_url(&abs_url(base, img, "src")))
            .filter(|u| !u.is_empty());
        mangas.push(SManga {
            url: url_without_domain(&abs_url(base, element, "href")),
            title: Some(jsoup_text(heading)),
            thumbnail_url: thumb,
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn extract_alt_and_description(
    doc: &Html,
    base: &Url,
    title: &str,
) -> Result<(Vec<String>, Option<String>), SourceError> {
    let paragraph_sel = selector(".serie-texto p")?;
    let mut alt_titles = Vec::new();
    let mut md = MarkdownDescription::default();
    let title_trimmed = title.trim();
    for p in doc.select(&paragraph_sel) {
        let mut html = p.inner_html();
        for child in p.children() {
            if let Node::Text(text) = child.value()
                && text.contains(ALT_NAME_LABEL)
            {
                let raw_alt = substring_after(text, ALT_NAME_LABEL).trim();
                if !raw_alt.is_empty() && !raw_alt.eq_ignore_ascii_case(title_trimmed) {
                    alt_titles.push(raw_alt.to_owned());
                }
                html = html.replace(&*text.text, "");
            }
        }
        md.description_html(&html, base.as_str(), false);
    }
    Ok((alt_titles, md.build()))
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let li_sel = selector(".capitulos li")?;
    let a_sel = selector("a")?;
    let mut chapters = Vec::new();
    for li in doc.select(&li_sel) {
        let Some(link) = li.select(&a_sel).next() else {
            continue;
        };
        let parsed = li
            .attr("data-cap")
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite());
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter.chapter_number is f32 (ADR-010)"
        )]
        let chapter_number = parsed.map_or(-1.0_f32, |v| v as f32);
        chapters.push(SChapter {
            url: url_without_domain(&abs_url(base, link, "href")),
            name: jsoup_text(link),
            chapter_number,
            number: parsed.map(chapter_number_string),
            scanlator: None,
            date_upload: 0,
            memo: Map::new(),
            ..Default::default()
        });
    }
    chapters.reverse();
    Ok(chapters)
}

#[async_trait]
impl Source for BRYaoi {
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
        Err(SourceError::Unsupported)
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search(page, "", &[]).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = Self::search_url(page, query)?;
        let (doc, base) = self.fetch_document(url.as_str()).await?;
        let mangas = parse_mangas(&doc, &base)?;
        let next_sel = selector(".next.page-numbers")?;
        let has_next_page = doc.select(&next_sel).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.fetch_document(&Self::manga_url(&manga)).await?;
        let heading_sel = selector("h1")?;
        let heading = doc
            .select(&heading_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("manga title not found".to_owned()))?;
        let title = manga_title(&heading);
        let cover_sel = selector(".serie-capa img")?;
        let genre_sel = selector(".serie-infos a")?;
        let categories: Vec<String> = doc.select(&genre_sel).map(jsoup_text).collect();
        let status = if categories
            .iter()
            .any(|c| c == "Completo" || c == "Concluído")
        {
            2
        } else if categories.iter().any(|c| c == "Hiatus") {
            6
        } else {
            0
        };
        let original_language = categories
            .iter()
            .find_map(|c| comic_type_language(c))
            .map(str::to_owned);
        let content_rating = categories
            .iter()
            .any(|c| c == "Adulto")
            .then_some(ContentRating::Adults);
        let (alt_titles, description) = extract_alt_and_description(&doc, &base, &title)?;
        let genre_joined = categories.join(", ");
        let updated_manga = SManga {
            url: url_without_domain(base.as_str()),
            title: Some(title),
            alt_titles,
            thumbnail_url: doc
                .select(&cover_sel)
                .next()
                .map(|image| original_url(&abs_url(&base, image, "src")))
                .filter(|u| !u.is_empty()),
            description,
            genre: (!genre_joined.is_empty()).then_some(genre_joined),
            genres: categories,
            artist: None,
            author: None,
            status,
            original_language,
            content_rating,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        };
        let chapters = if fetch_chapters {
            parse_chapters(&doc, &base)?
        } else {
            Vec::new()
        };
        let related = parse_mangas(&doc, &base)?;
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters,
            related: Some(related),
        })
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Ok(false);
        };
        if parsed.host_str() != Some("bryaoi.com") {
            return Ok(false);
        }
        let first = parsed.path_segments().and_then(|mut segs| segs.next());
        Ok(matches!(first, Some("yaoi" | "ler")))
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Err(SourceError::NotFound);
        };
        if parsed.host_str() != Some("bryaoi.com") {
            return Err(SourceError::NotFound);
        }
        let first = parsed.path_segments().and_then(|mut segs| segs.next());
        let series_url = match first {
            Some("yaoi") => url.to_owned(),
            Some("ler") => {
                let (doc, base) = self.fetch_document(url).await?;
                let sel = selector(".capa_video a")?;
                let link = doc
                    .select(&sel)
                    .next()
                    .ok_or_else(|| SourceError::Other("series link not found".to_owned()))?;
                abs_url(&base, link, "href")
            }
            _ => return Err(SourceError::NotFound),
        };
        let stub = SManga {
            url: url_without_domain(&series_url),
            title: Some(String::new()),
            ..SManga::default()
        };
        let update = self.manga_update(stub, Vec::new(), true, false).await?;
        Ok(ResolvedResource::Manga {
            manga: update.manga,
            chapter: None,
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
        let (doc, base) = self.fetch_document(&Self::chapter_url(chapter)).await?;
        let image_sel = selector("#images_all img")?;
        Ok(doc
            .select(&image_sel)
            .enumerate()
            .map(|(index, element)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, element, "src")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
    fn trims_the_reader_site_title_down_to_the_manga_name() {
        assert_eq!(manga_title("Ler Beijo de Anjo Online"), "Beijo de Anjo");
        assert_eq!(
            manga_title("Ler O Melhor Atirador Online"),
            "O Melhor Atirador"
        );
        assert_eq!(manga_title("Something Else"), "Something Else");
    }

    #[test]
    fn builds_the_search_url_with_the_query_parameter() {
        assert_eq!(
            BRYaoi::search_url(1, "").expect("url").as_str(),
            "https://bryaoi.com/yaoi/page/1?s=&cat=-15"
        );
        assert_eq!(
            BRYaoi::search_url(2, "love").expect("url").as_str(),
            "https://bryaoi.com/yaoi/page/2?s=love&cat=-15"
        );
    }

    #[test]
    fn strips_the_site_origin_from_links() {
        assert_eq!(
            url_without_domain("https://bryaoi.com/yaoi/beijo-de-anjo-online/"),
            "/yaoi/beijo-de-anjo-online/"
        );
    }

    #[test]
    fn upgrades_thumbnail_urls() {
        assert_eq!(
            original_url("https://bryaoi.com/wp-content/uploads/cover_178.jpg"),
            "https://bryaoi.com/wp-content/uploads/cover.jpg"
        );
    }
}
