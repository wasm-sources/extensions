#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod html;
mod markdown;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;
use url::form_urlencoded;

use crate::date::parse_local_date;
use crate::html::{abs_url, child, doc_base_url, jsoup_text, parse_selector, strip_domain};
use crate::markdown::MarkdownBuilder;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://sexkomix2.com";
const SORT_VIEWS: &str = "prosmotr";
const SORT_DATE: &str = "date";

const FILTER_HINT: &str =
    "Text search ignores category, tag, studio and list; of those only the first one set is used";

static TITLE_PREFIX: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:porn comic|comic porno|porno comic|порно комикс)\s+").ok()
});

pub struct SexKomix2 {
    info: SourceInfo,
    lang: &'static str,
    net: Net,
}

fn source_id(lang: &str) -> i64 {
    match lang {
        "de" => 6_301_699_577_565_182_480,
        "es" => 4_891_302_486_480_848_697,
        "pt" => 4_410_794_784_958_912_887,
        "ru" => 3_754_032_734_031_888_339,
        _ => 3_877_278_900_974_745_213,
    }
}

fn filter_hint(lang: &str) -> &'static str {
    match lang {
        "de" => "Tippe auf „Zurücksetzen“, um die Filter zu laden",
        "es" => "Pulse 'Restablecer' para cargar los filtros",
        "ru" => "Нажмите «Сбросить», чтобы загрузить фильтры",
        _ => "Tap 'Reset' to load filters",
    }
}

impl SexKomix2 {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let lang: &'static str = match lang {
            "de" => "de",
            "es" => "es",
            "pt" => "pt",
            "ru" => "ru",
            _ => "en",
        };
        Self {
            info: SourceInfo {
                id: source_id(lang),
                name: "SexKomix2".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("SexKomix2 ({})", lang.to_uppercase()),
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

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn list_url(&self, path: &str, page: i32, sort: &str, query: Option<(&str, &str)>) -> String {
        let mut url = format!("{BASE_URL}/{path}/");
        let mut parameters = form_urlencoded::Serializer::new(String::new());
        parameters.append_pair("lang", self.lang);
        if let Some((key, value)) = query {
            parameters.append_pair(key, value);
        }
        parameters.append_pair("sort", sort);
        parameters.append_pair("page", &page.to_string());
        url.push('?');
        url.push_str(&parameters.finish());
        url
    }

    async fn fetch_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let list_sel = parse_selector("#sorting_block_box ~ ul#comix_directory > li.comix")?;
        let title_sel = parse_selector(".comix_title")?;
        let image_sel = parse_selector("img.comix_img")?;
        let tag_sel = parse_selector("ul.tags_ul a")?;
        let mut mangas = Vec::new();
        for item in doc.select(&list_sel) {
            let Some(link) = child(item, "a") else {
                continue;
            };
            let Some(title) = item.select(&title_sel).next().map(jsoup_text) else {
                continue;
            };
            let tags: Vec<String> = item.select(&tag_sel).map(jsoup_text).collect();
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, link, "href")),
                title: Some(clean_title(&title)),
                thumbnail_url: item
                    .select(&image_sel)
                    .next()
                    .map(|img| abs_url(&base, img, "data-src")),
                genre: join_or_none(&tags),
                ..SManga::default()
            });
        }
        let next_sel = parse_selector("a.pstr-next")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_sel).next().is_some(),
        })
    }

    fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
        let info_sel = parse_selector("#comix_description .right_box")?;
        let heading_sel = parse_selector("h1")?;
        let cover_sel = parse_selector("meta[property=\"og:image\"]")?;
        let studio_sel = parse_selector("a[href*=\"/studios/\"]")?;
        let category_sel = parse_selector("a[href*=\"/categories/\"]")?;
        let tag_sel = parse_selector("a[href*=\"/tag_pagex/\"]")?;
        let description_sel = parse_selector(".info_box > p:not(#image-count)")?;
        let info = doc
            .select(&info_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing comic info box".to_owned()))?;
        let heading = info
            .select(&heading_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing comic heading".to_owned()))?;
        let author = join_or_none(&info.select(&studio_sel).map(jsoup_text).collect::<Vec<_>>());
        let mut seen = HashSet::new();
        let mut genres = Vec::new();
        for text in info
            .select(&category_sel)
            .chain(info.select(&tag_sel))
            .map(jsoup_text)
        {
            if seen.insert(text.to_lowercase()) {
                genres.push(text);
            }
        }
        let mut builder = MarkdownBuilder::default().description(
            info.select(&description_sel)
                .next()
                .map(jsoup_text)
                .as_deref(),
        );
        if let Some(caution) = vip_caution(doc) {
            builder = builder.description(Some(&caution));
        }
        Ok(SManga {
            title: Some(clean_title(&heading)),
            thumbnail_url: doc
                .select(&cover_sel)
                .next()
                .map(|meta| abs_url(base, meta, "content")),
            author,
            genre: join_or_none(&genres),
            description: builder.build(),
            initialized: true,
            ..SManga::default()
        })
    }

    fn chapter_scanlator(doc: &Html) -> Option<String> {
        let selector = parse_selector("#comix_description a[href*=\"/translator/\"]").ok()?;
        join_or_none(&doc.select(&selector).map(jsoup_text).collect::<Vec<_>>())
    }

    fn chapter_date(doc: &Html) -> i64 {
        let Ok(date_icon_sel) = parse_selector("img[data-src$=\"/date.svg\"]") else {
            return 0;
        };
        let Ok(value_sel) = parse_selector(".cifra-info-set") else {
            return 0;
        };
        let Ok(item_sel) = parse_selector("li") else {
            return 0;
        };
        let date = doc
            .select(&item_sel)
            .find(|item| item.select(&date_icon_sel).next().is_some())
            .and_then(|item| item.select(&value_sel).next())
            .map(jsoup_text);
        parse_local_date(date.as_deref())
    }
}

fn vip_caution(doc: &Html) -> Option<String> {
    let box_sel = parse_selector("#caution_box").ok()?;
    let link_sel = parse_selector("a[href*=\"/vip/\"]").ok()?;
    let text_sel = parse_selector("p").ok()?;
    doc.select(&box_sel)
        .find(|caution| caution.select(&link_sel).next().is_some())
        .and_then(|caution| caution.select(&text_sel).next())
        .map(jsoup_text)
}

fn join_or_none(texts: &[String]) -> Option<String> {
    let joined = texts.join(", ");
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

fn clean_title(title: &str) -> String {
    TITLE_PREFIX
        .as_ref()
        .map_or_else(|| title.to_owned(), |re| re.replace(title, "").into_owned())
}

fn sort_value(state: i32) -> &'static str {
    match state {
        1 => "like",
        2 => SORT_DATE,
        _ => SORT_VIEWS,
    }
}

fn sort_state(changes: &[FilterChange]) -> i32 {
    changes
        .iter()
        .find(|change| change.position == 1)
        .and_then(|change| change.select_state)
        .unwrap_or(0)
}

fn text_state(changes: &[FilterChange], position: i32) -> String {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.text_state.clone())
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn is_best(changes: &[FilterChange]) -> bool {
    changes
        .iter()
        .find(|change| change.position == 4)
        .and_then(|change| change.select_state)
        == Some(1)
}

#[async_trait]
impl Source for SexKomix2 {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
            Filter::Select {
                name: "Sort by".to_owned(),
                values: ["Views", "Likes", "Date"]
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Text {
                name: "Tag".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "Studio".to_owned(),
                default: String::new(),
            },
            Filter::Select {
                name: "List".to_owned(),
                values: ["All", "Best"]
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: filter_hint(self.lang).to_owned(),
            },
        ])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list(&self.list_url("home", page, SORT_VIEWS, None))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list(&self.list_url("home", page, SORT_DATE, None))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = sort_value(sort_state(filters));
        let tag = text_state(filters, 2);
        let studio = text_state(filters, 3);
        let url = if !query.trim().is_empty() {
            self.list_url("search", page, sort, Some(("q", query.trim())))
        } else if !tag.is_empty() {
            self.list_url("tag_pagex", page, sort, Some(("t", &tag)))
        } else if !studio.is_empty() {
            self.list_url("studios", page, sort, Some(("cat", &studio)))
        } else if is_best(filters) {
            self.list_url("zone", page, sort, Some(("go", "best")))
        } else {
            self.list_url("home", page, sort, None)
        };
        self.fetch_list(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        let scanlator = Self::chapter_scanlator(&doc);
        let date_upload = Self::chapter_date(&doc);
        let mut details = Self::parse_details(&doc, &base)?;
        details.url.clone_from(&manga.url);
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![SChapter {
                url: manga.url,
                name: "Chapter".to_owned(),
                scanlator,
                date_upload,
                ..SChapter::default()
            }],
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
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        let image_sel = parse_selector("ul#comix_pages_ul > li img[data-src]")?;
        Ok(doc
            .select(&image_sel)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "data-src")),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_title_drops_the_site_prefix() {
        assert_eq!(clean_title("Porn comic Demon Slayer"), "Demon Slayer");
        assert_eq!(clean_title("Порно комикс Наруто"), "Наруто");
        assert_eq!(clean_title("Demon Slayer"), "Demon Slayer");
    }

    #[test]
    fn list_url_puts_the_language_first() {
        let source = SexKomix2::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(
            source.list_url("home", 1, SORT_DATE, None),
            "https://sexkomix2.com/home/?lang=en&sort=date&page=1"
        );
        assert_eq!(
            source.list_url("search", 2, SORT_VIEWS, Some(("q", "love"))),
            "https://sexkomix2.com/search/?lang=en&q=love&sort=prosmotr&page=2"
        );
    }

    #[test]
    fn sort_values_follow_the_site_sort_keys() {
        assert_eq!(sort_value(0), "prosmotr");
        assert_eq!(sort_value(1), "like");
        assert_eq!(sort_value(2), "date");
    }
}
