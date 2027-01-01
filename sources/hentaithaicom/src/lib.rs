mod layer;
mod markdown;
mod theme;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::layer::{fetch_layered_image, layered_image_url};
use crate::theme::{
    DetailsInput, POPULAR_TAG_ID, SortOrder, abs_url_opt, build_manga_details, css_card_list_parse,
    doc_base_url, element_image_url, gallery_id, jsoup_text, manga_url, parse_filter_selection,
    parse_selector, parse_tags, query_param, site_url, sort_filter, tag_filter,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentaithai.com";
const SOURCE_ID: i64 = 2_702_202_332_509_828_044;
const TITLE: &str = "HentaiThai";
const PAGE_SELECTOR: &str =
    "section#image-container figure.manga-page:not(#image-bw) img.img-fluid";

static TAG_TITLE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(\w+):\s*(.+)$").ok());

pub struct HentaiThaiCom {
    info: SourceInfo,
    net: Net,
    tags: Mutex<Option<Vec<(String, String)>>>,
}

impl HentaiThaiCom {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: TITLE.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{TITLE} ({})", lang.to_uppercase()),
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
        let mangas = card_list_parse(&doc, &base, "a.doujin-item")?;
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

fn latest_url(page: i32) -> Result<Url, SourceError> {
    Url::parse(&format!("{BASE_URL}/page-{page}"))
        .map_err(|error| SourceError::Other(format!("invalid latest url: {error}")))
}

fn tag_url(tag_id: &str, page: i32) -> Result<Url, SourceError> {
    let segment = if page == 1 {
        format!("tag-{tag_id}")
    } else {
        format!("tag-{tag_id}-page-{page}")
    };
    Url::parse(&format!("{BASE_URL}/{segment}"))
        .map_err(|error| SourceError::Other(format!("invalid tag url: {error}")))
}

fn card_list_parse(
    doc: &Html,
    base: &Url,
    card_selector: &str,
) -> Result<Vec<SManga>, SourceError> {
    let card_sel = parse_selector(card_selector)?;
    let h3_sel = parse_selector("h3")?;
    let cover_sel = parse_selector(".doujin-cover img.img-fluid")?;
    let layer_sel = parse_selector("img.hc-card-layer")?;
    doc.select(&card_sel)
        .map(|card| {
            let href = abs_url_opt(base, card, "href").unwrap_or_default();
            let url = manga_url(&href)?;
            let title = card
                .select(&h3_sel)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other(format!("missing title for {url}")))?;
            let thumbnail_url = card
                .select(&cover_sel)
                .next()
                .and_then(|img| abs_url_opt(base, img, "src"))
                .map(|cover| {
                    let layer = card
                        .select(&layer_sel)
                        .next()
                        .and_then(|img| abs_url_opt(base, img, "src"));
                    layered_image_url(&cover, layer.as_deref())
                });
            Ok(SManga {
                url,
                title: Some(title),
                thumbnail_url,
                ..SManga::default()
            })
        })
        .collect()
}

fn has_next_page(doc: &Html) -> Result<bool, SourceError> {
    let older_sel = parse_selector("a[href]:not(.disabled)")?;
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

fn tag_label(tag: ElementRef<'_>) -> (Option<String>, String) {
    let title_attr = tag.attr("title").unwrap_or_default();
    let fragment = Html::parse_fragment(title_attr);
    let raw: String = fragment.root_element().text().collect();
    let tooltip = raw.trim();
    if let Some(re) = TAG_TITLE_RE.as_ref()
        && let Some(caps) = re.captures(tooltip)
        && let (Some(cat), Some(name)) = (caps.get(1), caps.get(2))
    {
        return (Some(cat.as_str().to_owned()), name.as_str().to_owned());
    }
    (None, jsoup_text(tag))
}

fn manga_details_parse(doc: &Html, base: &Url, url: String) -> Result<SManga, SourceError> {
    let title_sel = parse_selector("#doujin-details h1")?;
    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other(format!("missing title for {url}")))?;
    let details_sel = parse_selector("#doujin-details")?;
    let details = doc
        .select(&details_sel)
        .next()
        .ok_or_else(|| SourceError::Other(format!("missing details for {url}")))?;
    let alt_sel = parse_selector("#doujin-details h1 + p")?;
    let alt_title = doc
        .select(&alt_sel)
        .next()
        .map(jsoup_text)
        .filter(|s| !s.is_empty());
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
        tag_label,
    )
}

#[async_trait]
impl Source for HentaiThaiCom {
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
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = fetch_layered_image(&self.net, &url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        fetch_layered_image(&self.net, url).await
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use image::{ImageFormat, Rgba, RgbaImage};

    use super::*;
    use crate::layer::{composite_layers, split_layered_url};

    #[test]
    fn card_list_encodes_optional_layer_in_fragment() {
        let base = Url::parse("https://hentaithai.com/top-doujin/").unwrap();
        let doc = Html::parse_document(
            r#"
            <a class="doujin-item" href="/t53664">
                <div class="doujin-cover">
                    <img class="img-fluid" src="https://s2.example/clean/1.webp">
                    <img class="hc-card-layer" src="https://s2.example/layer/1.png">
                </div>
                <h3>Layered Title</h3>
            </a>
            <a class="doujin-item" href="/t53665">
                <div class="doujin-cover">
                    <img class="img-fluid" src="https://s2.example/plain/2.webp">
                </div>
                <h3>Plain Title</h3>
            </a>
            "#,
        );
        let mangas = card_list_parse(&doc, &base, "a.doujin-item").unwrap();
        assert_eq!(mangas.len(), 2);
        assert_eq!(mangas.first().unwrap().url, "t53664");
        assert_eq!(
            mangas.first().unwrap().title.as_deref(),
            Some("Layered Title")
        );
        assert_eq!(
            mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://s2.example/clean/1.webp#https://s2.example/layer/1.png")
        );
        assert_eq!(mangas.get(1).unwrap().url, "t53665");
        assert_eq!(
            mangas.get(1).unwrap().thumbnail_url.as_deref(),
            Some("https://s2.example/plain/2.webp")
        );
    }

    #[test]
    fn details_parse_extracts_artist_group_genres_and_alt_title() {
        let base = Url::parse("https://hentaithai.com/t100").unwrap();
        let doc = Html::parse_document(
            r#"
            <div id="doujin-details">
                <h1>Main Title</h1>
                <p>Alt Title</p>
                <p class="card-text">Some synopsis</p>
                <a href="/tag-1" title="Artist: Alice">Alice</a>
                <a href="/tag-2" title="Group: Bob Circle">Bob Circle</a>
                <a href="/tag-3" title="Tag: Comedy">Comedy</a>
                <a href="/tag-4" title="Parody: Original">Original</a>
            </div>
            <section id="image-container">
                <figure class="manga-page" id="image-bw"><img class="img-fluid" src="https://s1.example/bw.jpg"></figure>
                <figure class="manga-page"><img class="img-fluid" src="https://s2.example/1.webp" data-layer="https://s2.example/1-text.png"></figure>
            </section>
            "#,
        );
        let manga = manga_details_parse(&doc, &base, "t100".to_owned()).unwrap();
        assert_eq!(manga.title.as_deref(), Some("Main Title"));
        assert_eq!(manga.author.as_deref(), Some("Alice"));
        assert_eq!(manga.artist.as_deref(), Some("Alice"));
        assert_eq!(manga.genre.as_deref(), Some("Comedy, Original"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://s2.example/1.webp#https://s2.example/1-text.png")
        );
        assert_eq!(
            manga.description.as_deref(),
            Some("Some synopsis\n\n**Alternative Names:**\n- Alt Title")
        );
    }

    #[test]
    fn next_page_ignores_disabled_older_button() {
        let disabled = Html::parse_document(r#"<a href="/page-2" class="disabled">เก่ากว่า</a>"#);
        assert!(!has_next_page(&disabled).unwrap());
        let active = Html::parse_document(r#"<a href="/page-2">เก่ากว่า</a>"#);
        assert!(has_next_page(&active).unwrap());
        let search_next = Html::parse_document(r#"<a href="/search/?q=a&page=2">ถัดไป</a>"#);
        assert!(has_next_page(&search_next).unwrap());
    }

    #[test]
    fn composite_layers_resizes_and_overlays_transparent_layer() {
        let base = RgbaImage::from_pixel(4, 4, Rgba([255, 0, 0, 255]));
        let mut layer = RgbaImage::from_pixel(2, 2, Rgba([0, 0, 0, 0]));
        layer.put_pixel(0, 0, Rgba([0, 0, 255, 255]));

        let mut base_buf = Cursor::new(Vec::new());
        base.write_to(&mut base_buf, ImageFormat::Png).unwrap();
        let mut layer_buf = Cursor::new(Vec::new());
        layer.write_to(&mut layer_buf, ImageFormat::Png).unwrap();

        let out = composite_layers(base_buf.get_ref(), layer_buf.get_ref()).unwrap();
        let decoded = image::load_from_memory(&out).unwrap().into_rgba8();
        assert_eq!(decoded.dimensions(), (4, 4));
        assert_eq!(decoded.get_pixel(0, 0), &Rgba([0, 0, 255, 255]));
        assert_eq!(decoded.get_pixel(3, 3), &Rgba([255, 0, 0, 255]));

        let split = split_layered_url("https://s2.example/1.webp#https://s2.example/layer.png");
        assert_eq!(
            split,
            Some((
                "https://s2.example/1.webp".to_owned(),
                "https://s2.example/layer.png".to_owned()
            ))
        );
    }

    #[test]
    fn webview_urls_include_slash_separator() {
        assert_eq!(
            site_url(BASE_URL, "t53664"),
            "https://hentaithai.com/t53664"
        );
    }

    #[test]
    fn css_cards_parse_layered_and_plain_backgrounds() {
        let base = Url::parse("https://hentaithai.com/top-day/").unwrap();
        let doc = Html::parse_document(
            r#"
            <style>
            .post_0 { background-image: url('https://cdn/layer.png'), url('https://cdn/base.webp'); }
            .post_0:hover { background-image: url('https://cdn/hover.webp'); }
            .post_1 { background-image: url('https://cdn/plain.webp'); }
            </style>
            <a class="col-6" href="/t12"><div class="doujin_post post_0"></div><div class="doujin_frame_h">One</div></a>
            <a class="col-6" href="/forum/index.php?topic=34.0"><div class="doujin_post post_1"></div><div class="doujin_frame_h">Two</div></a>
            "#,
        );
        let mangas = css_card_list_parse(&doc, &base).unwrap();
        assert_eq!(mangas.len(), 2);
        assert_eq!(mangas.first().unwrap().url, "t12");
        assert_eq!(
            mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://cdn/base.webp#https://cdn/layer.png")
        );
        assert_eq!(mangas.get(1).unwrap().url, "t34");
        assert_eq!(
            mangas.get(1).unwrap().thumbnail_url.as_deref(),
            Some("https://cdn/plain.webp")
        );
    }
}
