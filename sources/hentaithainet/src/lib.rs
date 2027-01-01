mod layer;
mod markdown;
mod theme;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::layer::fetch_layered_image;
use crate::theme::{
    DetailsInput, POPULAR_TAG_ID, SortOrder, build_manga_details, css_card_list_parse,
    doc_base_url, element_image_url, gallery_id, jsoup_text, parse_filter_selection,
    parse_selector, parse_tags, query_param, site_url, sort_filter, tag_filter,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentaithai.net";
const SOURCE_ID: i64 = 4_193_399_775_119_194_496;
const PAGE_SIZE: i32 = 24;
const PAGE_SELECTOR: &str = "div.col-12 > p img.img-fluid:not([src*=change-to-bw])";

pub struct HentaiThaiNet {
    info: SourceInfo,
    net: Net,
    tags: Mutex<Option<Vec<(String, String)>>>,
}

impl HentaiThaiNet {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "HentaiThai.net".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("HentaiThai.net ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            tags: Mutex::new(None),
        }
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn get_manga_list(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let final_url = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        if query_param(&final_url, "page") != query_param(url, "page") {
            return Ok(MangasPage::default());
        }
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        let mangas = css_card_list_parse(&doc, &base)?;
        let has_next_page = has_next_page(&doc)?;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn load_tags(&self) -> Result<Vec<(String, String)>, SourceError> {
        if let Ok(guard) = self.tags.lock()
            && let Some(cached) = guard.as_ref()
        {
            return Ok(cached.clone());
        }
        let (doc, _) = self.get_document(&site_url(BASE_URL, "top-tag/")).await?;
        let parsed = parse_tags(&doc)?;
        if let Ok(mut guard) = self.tags.lock() {
            *guard = Some(parsed.clone());
        }
        Ok(parsed)
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let Some(id) = gallery_id(url) else {
            return Ok(None);
        };
        let manga_path = format!("t{id}");
        let (doc, doc_base) = self.get_document(&site_url(BASE_URL, &manga_path)).await?;
        Ok(Some(manga_details_parse(&doc, &doc_base, manga_path)?))
    }
}

fn forum_url() -> Result<Url, SourceError> {
    Url::parse(&site_url(BASE_URL, "forum/index.php"))
        .map_err(|error| SourceError::Other(format!("invalid forum url: {error}")))
}

fn latest_url(page: i32) -> Result<Url, SourceError> {
    let mut url = forum_url()?;
    let start = page.saturating_sub(1).saturating_mul(PAGE_SIZE);
    url.query_pairs_mut()
        .append_pair("board", &format!("1.{start}"));
    Ok(url)
}

fn tag_url(tag_id: &str, page: i32) -> Result<Url, SourceError> {
    let mut url = forum_url()?;
    let start = page.saturating_sub(1).saturating_mul(PAGE_SIZE);
    url.query_pairs_mut()
        .append_pair("action", "tags")
        .append_pair("tagid", tag_id)
        .append_pair("start", &start.to_string());
    Ok(url)
}

fn has_next_page(doc: &Html) -> Result<bool, SourceError> {
    let older_sel = parse_selector("button[onclick]")?;
    if doc
        .select(&older_sel)
        .any(|el| jsoup_text(el).contains("เก่ากว่า"))
    {
        return Ok(true);
    }
    let next_sel = parse_selector("a[href]")?;
    Ok(doc
        .select(&next_sel)
        .any(|el| jsoup_text(el).contains("ถัดไป")))
}

fn manga_details_parse(doc: &Html, base: &Url, url: String) -> Result<SManga, SourceError> {
    let title_sel = parse_selector("li.breadcrumb-item.active")?;
    let raw_title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other(format!("missing breadcrumb title for {url}")))?;
    let title = raw_title
        .strip_prefix("อ่าน: ")
        .unwrap_or(&raw_title)
        .to_owned();
    let card_sel = parse_selector(".card")?;
    let h1_sel = parse_selector("h1")?;
    let details = doc
        .select(&card_sel)
        .find(|card| card.select(&h1_sel).next().is_some())
        .ok_or_else(|| SourceError::Other(format!("missing details card for {url}")))?;
    let card_h1_sel = parse_selector(".card h1")?;
    let prefix = format!("{title} | ");
    let alt_title = doc
        .select(&card_h1_sel)
        .next()
        .map(jsoup_text)
        .and_then(|h1| {
            let stripped = h1.strip_prefix(&prefix).unwrap_or(&h1);
            (stripped != title && !stripped.is_empty()).then(|| stripped.to_owned())
        });
    build_manga_details(
        DetailsInput {
            doc,
            base,
            url,
            title,
            details,
            alt_title,
            page_selector: PAGE_SELECTOR,
        },
        |tag| (None, jsoup_text(tag)),
    )
}

#[async_trait]
impl Source for HentaiThaiNet {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut filters = vec![sort_filter()];
        let cached = self.tags.lock().ok().and_then(|guard| guard.clone());
        if let Some(tags) = cached {
            if !tags.is_empty() {
                filters.push(tag_filter(&tags));
            }
        } else {
            let _preload = self.load_tags().await;
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: "Tap 'Reset' to load filters".to_owned(),
            });
        }
        Ok(filters)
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
        let url = if page == 1 {
            Url::parse(&site_url(BASE_URL, "top-doujin/"))
                .map_err(|error| SourceError::Other(format!("invalid popular url: {error}")))?
        } else {
            tag_url(POPULAR_TAG_ID, page)?
        };
        self.get_manga_list(&url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = latest_url(page)?;
        self.get_manga_list(&url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(parsed) = Url::parse(query)
            && matches!(parsed.scheme(), "http" | "https")
        {
            let mangas = self.manga_by_url(&parsed).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        if !query.is_empty() {
            let mut url = Url::parse(&site_url(BASE_URL, "search/"))
                .map_err(|error| SourceError::Other(format!("invalid search url: {error}")))?;
            {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("q", query);
                if page > 1 {
                    pairs.append_pair("page", &page.to_string());
                }
            }
            return self.get_manga_list(&url).await;
        }
        let (sort, tag_index) = parse_filter_selection(filters);
        if let Some(idx) = tag_index {
            let tags = self.load_tags().await?;
            if let Some((_, tag_id)) = tags.get(idx) {
                let url = tag_url(tag_id, page)?;
                return self.get_manga_list(&url).await;
            }
        }
        if let Some(path) = sort.ranking_path() {
            let (doc, base) = self.get_document(&site_url(BASE_URL, path)).await?;
            return Ok(MangasPage {
                mangas: css_card_list_parse(&doc, &base)?,
                has_next_page: false,
            });
        }
        if sort == SortOrder::Latest {
            self.latest(page).await
        } else {
            self.popular(page).await
        }
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_document(&site_url(BASE_URL, &manga.url)).await?;
        let updated = manga_details_parse(&doc, &base, manga.url.clone())?;
        let chapters = vec![SChapter {
            url: manga.url,
            name: "Oneshot".to_owned(),
            ..SChapter::default()
        }];
        Ok(MangaUpdate {
            manga: updated,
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
            manga.map(|manga| site_url(BASE_URL, &manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(site_url(BASE_URL, &chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_document(&site_url(BASE_URL, &chapter.url)).await?;
        let selector = parse_selector(PAGE_SELECTOR)?;
        Ok(doc
            .select(&selector)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(element_image_url(&base, img)),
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
        let fetched = fetch_layered_image(&self.net, &url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        fetch_layered_image(&self.net, url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forum_urls_match_expected_offsets() {
        assert_eq!(
            latest_url(1).unwrap().as_str(),
            "https://hentaithai.net/forum/index.php?board=1.0"
        );
        assert_eq!(
            latest_url(2).unwrap().as_str(),
            "https://hentaithai.net/forum/index.php?board=1.24"
        );
        assert_eq!(
            tag_url("3", 2).unwrap().as_str(),
            "https://hentaithai.net/forum/index.php?action=tags&tagid=3&start=24"
        );
    }

    #[test]
    fn details_parse_strips_breadcrumb_prefix_and_alt_title_prefix() {
        let base = Url::parse("https://hentaithai.net/t77").unwrap();
        let doc = Html::parse_document(
            r#"
            <li class="breadcrumb-item active">อ่าน: Main Title</li>
            <div class="card">
                <h1>Main Title | Original JP Title</h1>
                <p class="card-text">Synopsis text</p>
                <a href="/tag-10">Tag One</a>
                <a href="/tag-11">Tag Two</a>
            </div>
            <div class="col-12">
                <p>
                    <img class="img-fluid" src="https://cdn/change-to-bw.jpg">
                    <img class="img-fluid" src="https://cdn/1.webp" data-layer="https://cdn/1.png">
                </p>
            </div>
            "#,
        );
        let manga = manga_details_parse(&doc, &base, "t77".to_owned()).unwrap();
        assert_eq!(manga.title.as_deref(), Some("Main Title"));
        assert_eq!(manga.genre.as_deref(), Some("Tag One, Tag Two"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://cdn/1.webp#https://cdn/1.png")
        );
        assert_eq!(
            manga.description.as_deref(),
            Some("Synopsis text\n\n**Alternative Names:**\n- Original JP Title")
        );
    }

    #[test]
    fn next_page_detects_older_button_and_next_link() {
        let older = Html::parse_document(r#"<button onclick="go()">เก่ากว่า</button>"#);
        assert!(has_next_page(&older).unwrap());
        let next = Html::parse_document(r#"<a href="/search/?q=a&page=2">ถัดไป</a>"#);
        assert!(has_next_page(&next).unwrap());
        let empty = Html::parse_document("<div>end</div>");
        assert!(!has_next_page(&empty).unwrap());
    }

    #[test]
    fn tag_list_parses_top_tag_links() {
        let doc = Html::parse_document(
            r#"
            <a href="/tag-3">Popular</a>
            <a href="/tag-42">Romance</a>
            <a href="/tag-42-page-2">Ignored</a>
            "#,
        );
        assert_eq!(
            parse_tags(&doc).unwrap(),
            vec![
                ("Popular".to_owned(), "3".to_owned()),
                ("Romance".to_owned(), "42".to_owned()),
            ]
        );
    }
}
