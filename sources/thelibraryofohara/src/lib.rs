#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod html;

use std::sync::{Arc, LazyLock};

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

use crate::date::parse_instant;
use crate::html::{
    doc_base_url, elements_text, first_abs_url, first_of_type, jsoup_text, parse_selector,
    strip_domain,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://thelibraryofohara.com";

static REVERIE_LANG: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(French|Arabic|Italian|Indonesia|Spanish)").ok());

pub struct TheLibraryOfOhara {
    info: SourceInfo,
    lang: &'static str,
    net: Net,
}

fn source_id(lang: &str) -> i64 {
    match lang {
        "ar" => 8_205_252_065_972_088_770,
        "es" => 1_081_764_220_356_482_621,
        "fr" => 7_219_503_638_837_099_253,
        "id" => 4_379_246_890_416_497_052,
        "it" => 282_587_253_597_010_652,
        _ => 2_727_140_669_803_764_425,
    }
}

fn popular_selector(lang: &str) -> &'static str {
    match lang {
        "en" => concat!(
            "#categories-7 ul li.cat-item-589813936,",
            "#categories-7 ul li.cat-item-607613583, ",
            "#categories-7 ul li.cat-item-43972770, ",
            "#categories-7 ul li.cat-item-9363667, ",
            "#categories-7 ul li.cat-item-634609261, ",
            "#categories-7 ul li.cat-item-699200615, ",
            "#categories-7 ul li.cat-item-139757, ",
            "#categories-7 ul li.cat-item-22695, ",
            "#categories-7 ul li.cat-item-648324575"
        ),
        "id" => "#categories-7 ul li.cat-item-702404482, #categories-7 ul li.cat-item-699200615",
        "fr" | "ar" | "it" => "#categories-7 ul li.cat-item-699200615",
        _ => "#categories-7 ul li.cat-item-693784776, #categories-7 ul li.cat-item-699200615",
    }
}

fn site_lang(lang: &str) -> &'static str {
    match lang {
        "id" => "Indonesia",
        "es" => "Spanish",
        "it" => "Italian",
        "ar" => "Arabic",
        "fr" => "French",
        _ => "English",
    }
}

impl TheLibraryOfOhara {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let lang: &'static str = match lang {
            "ar" => "ar",
            "es" => "es",
            "fr" => "fr",
            "id" => "id",
            "it" => "it",
            _ => "en",
        };
        Self {
            info: SourceInfo {
                id: source_id(lang),
                name: "The Library of Ohara".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("The Library of Ohara ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            lang,
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn fetch_text(&self, url: &str) -> Result<(String, String), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok((response.text(), response.url))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    async fn get_popular_mangas(&self) -> Result<Vec<SManga>, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/")).await?;
        let item_sel = parse_selector(popular_selector(self.lang))?;
        let link_sel = parse_selector("a")?;
        Ok(doc
            .select(&item_sel)
            .map(|element| SManga {
                url: strip_domain(&first_abs_url(&base, element.select(&link_sel), "href")),
                title: Some(elements_text(element.select(&link_sel))),
                ..SManga::default()
            })
            .collect())
    }

    fn choose_chapter_thumbnail(
        lang: &str,
        doc: &Html,
        title: &str,
        article_sel: &scraper::Selector,
        title_sel: &scraper::Selector,
        img_sel: &scraper::Selector,
        base: &Url,
    ) -> Option<String> {
        let chapter_title = |article: ElementRef<'_>| elements_text(article.select(title_sel));
        let mut image = None;
        if title.contains("Reverie") {
            image = doc.select(article_sel).find(|article| {
                let chapter = chapter_title(*article);
                chapter.contains(site_lang(lang))
                    || (lang == "en"
                        && !REVERIE_LANG
                            .as_ref()
                            .is_some_and(|re| re.is_match(&chapter)))
            });
        }
        if title.contains("Chapter Secrets") && lang != "en" {
            image = doc.select(article_sel).find(|article| {
                let chapter = chapter_title(*article);
                (lang == "id" && chapter.contains("Indonesia"))
                    || (lang == "es" && !chapter.contains("Indonesia"))
            });
        }
        let article = image.or_else(|| first_of_type(doc.select(article_sel), "article"))?;
        Some(first_abs_url(base, article.select(img_sel), "src"))
    }

    fn parse_chapter_page(
        html: &Html,
        base: &Url,
    ) -> Result<(Vec<SChapter>, Option<String>), SourceError> {
        let article_sel = parse_selector("article")?;
        let link_sel = parse_selector("a.entry-thumbnail")?;
        let title_sel = parse_selector("h2.entry-title a")?;
        let time_sel = parse_selector("span.posted-on time")?;
        let next_sel = parse_selector("div.nav-previous a")?;
        let chapters = html
            .select(&article_sel)
            .map(|article| SChapter {
                url: strip_domain(&first_abs_url(base, article.select(&link_sel), "href")),
                name: elements_text(article.select(&title_sel)),
                date_upload: parse_instant(
                    article
                        .select(&time_sel)
                        .find_map(|time| time.attr("datetime")),
                ),
                ..SChapter::default()
            })
            .collect();
        let next = html
            .select(&next_sel)
            .find_map(|link| {
                link.attr("href")
                    .map(str::trim)
                    .filter(|href| !href.is_empty())
            })
            .map(str::to_owned);
        Ok((chapters, next))
    }

    async fn collect_chapter_pages(
        &self,
        first_page: (Vec<SChapter>, Option<String>),
        first_base: Url,
    ) -> Result<Vec<SChapter>, SourceError> {
        let mut all_chapters = Vec::new();
        let (mut chapters, mut next) = first_page;
        let mut base = first_base;
        loop {
            if chapters.is_empty() {
                break;
            }
            all_chapters.extend(chapters);
            let Some(href) = next else {
                break;
            };
            let next_url = base
                .join(&href)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            let (body, response_url) = self.fetch_text(next_url.as_str()).await?;
            let (parsed, page_base) = {
                let document = Html::parse_document(&body);
                let page_base = doc_base_url(&document, &response_url)?;
                (Self::parse_chapter_page(&document, &page_base)?, page_base)
            };
            base = page_base;
            (chapters, next) = parsed;
        }
        if all_chapters
            .first()
            .is_some_and(|chapter| chapter.name.contains("Reverie"))
        {
            let keep: &[&str] = match self.lang {
                "fr" => &["French"],
                "ar" => &["Arabic"],
                "it" => &["Italian"],
                "id" => &["Indonesia"],
                "es" => &["Spanish"],
                _ => &[],
            };
            all_chapters = if keep.is_empty() {
                all_chapters
                    .into_iter()
                    .filter(|chapter| {
                        !["French", "Arabic", "Italian", "Indonesia", "Spanish"]
                            .iter()
                            .any(|word| chapter.name.contains(word))
                    })
                    .collect()
            } else {
                all_chapters
                    .into_iter()
                    .filter(|chapter| keep.iter().any(|word| chapter.name.contains(word)))
                    .collect()
            };
            return Ok(all_chapters);
        }
        if self.lang == "es" {
            all_chapters.retain(|chapter| !chapter.name.contains("Indonesia"));
        }
        Ok(all_chapters)
    }
}

#[async_trait]
impl Source for TheLibraryOfOhara {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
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
        Ok(MangasPage {
            mangas: self.get_popular_mangas().await?,
            has_next_page: false,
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
        let needle = query.to_lowercase();
        let mangas = self
            .get_popular_mangas()
            .await?
            .into_iter()
            .filter(|manga| {
                manga
                    .title
                    .as_deref()
                    .is_some_and(|title| title.to_lowercase().contains(&needle))
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (body, response_url) = self.fetch_text(&Self::manga_url(&manga)).await?;
        let (title, thumbnail_url, first_page, base) = {
            let doc = Html::parse_document(&body);
            let base = doc_base_url(&doc, &response_url)?;
            let title_sel = parse_selector("h1.page-title")?;
            let title = doc
                .select(&title_sel)
                .next()
                .map_or_else(String::new, jsoup_text)
                .replace("Category: ", "");
            let article_sel = parse_selector("article")?;
            let entry_title_sel = parse_selector("h2.entry-title a")?;
            let img_sel = parse_selector("img")?;
            let thumbnail_url = Self::choose_chapter_thumbnail(
                self.lang,
                &doc,
                &title,
                &article_sel,
                &entry_title_sel,
                &img_sel,
                &base,
            );
            let first_page = Self::parse_chapter_page(&doc, &base)?;
            (title, thumbnail_url, first_page, base)
        };
        let chapters = if fetch_chapters {
            self.collect_chapter_pages(first_page, base).await?
        } else {
            chapters
        };
        let details = SManga {
            title: Some(title),
            thumbnail_url,
            description: Some(String::new()),
            status: 1,
            ..manga
        };
        Ok(MangaUpdate {
            manga: SManga {
                initialized: true,
                ..details
            },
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
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, _base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        let content_sel = parse_selector("div.entry-content")?;
        let image_sel = parse_selector("a img, img.size-full")?;
        let mut urls = Vec::new();
        for content in doc.select(&content_sel) {
            urls.extend(content.select(&image_sel));
        }
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.attr("data-orig-file").unwrap_or("").to_owned()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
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
