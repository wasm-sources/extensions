mod date;
mod filters;
mod html;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{Element, Html};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::{parse_absolute_date, parse_relative_date};
use crate::filters::{FILTERS, filter_list, query_params, selected_indexes};
use crate::html::{
    abs_url, contains_any, doc_base_url, jsoup_text, parse_selector, remove_query, strip_domain,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://komiku.org";
const API_URL: &str = "https://api.komiku.org";
const SOURCE_ID: i64 = 4_838_485_846_640_015_979;
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const UNKNOWN: i32 = 0;
const NEXT_PAGE_MARKER: &str = "span[hx-get]";
const PROMO_MARKER: &str = "komiku-promosi";

pub struct Komiku {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl Komiku {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Komiku".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Komiku ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn manga_list(&self, url: Url) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url.to_string()).await?;
        parse_manga_list(&doc, &base)
    }

    fn details_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    fn api_url(page: i32) -> String {
        if page > 1 {
            format!("{API_URL}/manga/page/{page}")
        } else {
            format!("{API_URL}/manga")
        }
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

fn api_url_with_queries(base: &str, pairs: &[(&str, &str)]) -> Result<Url, SourceError> {
    let mut url = Url::parse(base).map_err(|error| SourceError::Other(error.to_string()))?;
    if !pairs.is_empty() {
        let mut query = url.query_pairs_mut();
        for (key, value) in pairs {
            query.append_pair(key, value);
        }
    }
    Ok(url)
}

fn popular_url(page: i32) -> Result<Url, SourceError> {
    let base = if page > 1 {
        format!("{API_URL}/other/hot/page/{page}/")
    } else {
        format!("{API_URL}/other/hot/")
    };
    api_url_with_queries(&base, &[("orderby", "meta_value_num")])
}

fn search_url(
    page: i32,
    query: &str,
    indexes: &[usize; FILTERS.len()],
) -> Result<Url, SourceError> {
    let mut url = Url::parse(&Komiku::api_url(page))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    {
        let mut pairs = url.query_pairs_mut();
        if !query.is_empty() {
            pairs.append_pair("s", query);
        }
        for (param, value) in query_params(indexes) {
            pairs.append_pair(param, value);
        }
    }
    Ok(url)
}

fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_sel = parse_selector("div.bge")?;
    let title_sel = parse_selector("h3")?;
    let link_sel = parse_selector("a")?;
    let img_sel = parse_selector("img")?;
    let mut mangas = Vec::new();
    for element in doc.select(&item_sel) {
        let title = element
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let link = element
            .select(&link_sel)
            .find(|anchor| anchor.select(&title_sel).next().is_some())
            .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
        let thumbnail_url = element
            .select(&img_sel)
            .next()
            .map(|image| remove_query(&abs_url(base, image, "src")));
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(title),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: UNKNOWN,
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        });
    }
    let has_next_page = doc
        .select(&parse_selector(NEXT_PAGE_MARKER)?)
        .next()
        .is_some()
        || mangas.len() >= 10;
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn cell_after(doc: &Html, words: &[&str]) -> Result<Option<String>, SourceError> {
    let pair_sel = parse_selector("table.inftable td + td")?;
    for cell in doc.select(&pair_sel) {
        if let Some(previous) = cell.prev_sibling_element()
            && contains_any(&jsoup_text(previous), words)
        {
            return Ok(Some(jsoup_text(cell)));
        }
    }
    Ok(None)
}

fn row_cell_after(doc: &Html, words: &[&str]) -> Result<Option<String>, SourceError> {
    let row_sel = parse_selector("table.inftable tr")?;
    let pair_sel = parse_selector("td + td")?;
    for row in doc.select(&row_sel) {
        if contains_any(&jsoup_text(row), words)
            && let Some(cell) = row.select(&pair_sel).next()
        {
            return Ok(Some(jsoup_text(cell)));
        }
    }
    Ok(None)
}

fn build_description(doc: &Html) -> Result<String, SourceError> {
    let synopsis_sel = parse_selector("#Sinopsis > p, p.desc[itemprop=description]")?;
    let mut out = doc
        .select(&synopsis_sel)
        .next()
        .map_or_else(String::new, jsoup_text);
    if let Some(alternative) = row_cell_after(doc, &["Judul Indonesia", "Judul Alternatif"])?
        && !alternative.is_empty()
    {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str("Judul Alternatif: ");
        out.push_str(&alternative);
    }
    Ok(out)
}

fn parse_status(status: Option<&str>) -> i32 {
    let Some(status) = status else {
        return UNKNOWN;
    };
    let lower = status.to_lowercase();
    if lower.contains("ongoing") || lower.contains("on going") {
        return ONGOING;
    }
    if lower.contains("end") || lower.contains("completed") || lower.contains("tamat") {
        return COMPLETED;
    }
    UNKNOWN
}

fn genre_list(doc: &Html) -> Result<Option<String>, SourceError> {
    let genre_sel = parse_selector("ul.genre li.genre a span")?;
    let joined = doc
        .select(&genre_sel)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    Ok((!joined.is_empty()).then_some(joined))
}

fn cover_url(doc: &Html, base: &Url) -> Result<Option<String>, SourceError> {
    let cover_sel = parse_selector("div.ims > img, img[itemprop=image]")?;
    Ok(doc
        .select(&cover_sel)
        .next()
        .map(|image| remove_query(&abs_url(base, image, "src"))))
}

fn parse_details(doc: &Html, base: &Url, manga: &SManga) -> Result<SManga, SourceError> {
    let mut updated = manga.clone();
    updated.description = Some(build_description(doc)?);
    updated.author = cell_after(doc, &["Pengarang", "Komikus", "Author"])?;
    updated.genre = genre_list(doc)?;
    updated.status = parse_status(row_cell_after(doc, &["Status"])?.as_deref());
    updated.thumbnail_url = cover_url(doc, base)?;
    updated.initialized = true;
    Ok(updated)
}

fn parse_chapters(doc: &Html, base: &Url, now_ms: i64) -> Result<Vec<SChapter>, SourceError> {
    let row_sel = parse_selector("#Daftar_Chapter tr")?;
    let title_cell_sel = parse_selector("td.judulseries")?;
    let link_sel = parse_selector("a")?;
    let date_cell_sel = parse_selector("td.tanggalseries")?;
    let mut chapters = Vec::new();
    for row in doc.select(&row_sel) {
        if row.select(&title_cell_sel).next().is_none() {
            continue;
        }
        let link = row
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        let timestamp = row
            .select(&date_cell_sel)
            .next()
            .map_or_else(String::new, jsoup_text);
        let date_upload = if timestamp.contains("lalu") {
            parse_relative_date(&timestamp, now_ms)
        } else {
            parse_absolute_date(&timestamp)
        };
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name: jsoup_text(link),
            date_upload,
            chapter_number: -1.0,
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

#[async_trait]
impl Source for Komiku {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list(&[0; FILTERS.len()]))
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
        self.manga_list(popular_url(page)?).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = api_url_with_queries(&Self::api_url(page), &[("orderby", "modified")])?;
        self.manga_list(url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let indexes = selected_indexes(filters);
        self.manga_list(search_url(page, query, &indexes)?).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(Self::details_url(&manga)).await?;
        let details = parse_details(&doc, &base, &manga)?;
        let chapters = parse_chapters(&doc, &base, (self.now)())?;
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
        let manga_url = manga.map(Self::details_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = Self::chapter_url(chapter);
        let (doc, base) = self.get_doc(chapter_url.clone()).await?;
        let image_sel = parse_selector("#Baca_Komik img[data-src]")?;
        let images: Vec<String> = doc
            .select(&image_sel)
            .filter(|image| {
                !image
                    .attr("data-src")
                    .unwrap_or_default()
                    .contains(PROMO_MARKER)
            })
            .map(|image| abs_url(&base, image, "data-src"))
            .collect();
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: chapter_url.clone(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self
            .net
            .send(Request::get(url).header("Referer", page.url.clone()))
            .await?
            .success()?
            .into_fetched();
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
    fn popular_urls_switch_to_the_paged_endpoint_after_the_first_page() {
        assert_eq!(
            popular_url(1).unwrap().as_str(),
            "https://api.komiku.org/other/hot/?orderby=meta_value_num"
        );
        assert_eq!(
            popular_url(3).unwrap().as_str(),
            "https://api.komiku.org/other/hot/page/3/?orderby=meta_value_num"
        );
    }

    #[test]
    fn latest_urls_are_paged_without_a_trailing_slash() {
        assert_eq!(
            api_url_with_queries(&Komiku::api_url(1), &[("orderby", "modified")])
                .unwrap()
                .as_str(),
            "https://api.komiku.org/manga?orderby=modified"
        );
        assert_eq!(
            api_url_with_queries(&Komiku::api_url(2), &[("orderby", "modified")])
                .unwrap()
                .as_str(),
            "https://api.komiku.org/manga/page/2?orderby=modified"
        );
    }

    #[test]
    fn search_urls_put_the_query_before_the_filter_params() {
        let indexes = selected_indexes(&[]);
        assert_eq!(
            search_url(1, "love", &indexes).unwrap().as_str(),
            "https://api.komiku.org/manga?s=love&orderby=modified"
        );
        assert_eq!(
            search_url(2, "", &indexes).unwrap().as_str(),
            "https://api.komiku.org/manga/page/2?orderby=modified"
        );
    }

    #[test]
    fn statuses_match_the_original_keywords() {
        assert_eq!(parse_status(Some("Ongoing")), ONGOING);
        assert_eq!(parse_status(Some("Tamat")), COMPLETED);
        assert_eq!(parse_status(Some("Completed")), COMPLETED);
        assert_eq!(parse_status(None), UNKNOWN);
    }
}
