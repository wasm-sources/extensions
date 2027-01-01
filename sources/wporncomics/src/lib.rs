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
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;
use url::form_urlencoded;

use crate::date::parse_local_date;
use crate::html::{
    abs_url, child, doc_base_url, element_children, has_class, jsoup_text, parse_selector,
    strip_domain,
};
use crate::markdown::MarkdownBuilder;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SORT_VIEWS: i32 = 0;
const SORT_LIKES: i32 = 1;
const SORT_DATE: i32 = 2;

const FILTER_HINT: &str =
    "Text search ignores category, tag, studio and list; of those only the first one set is used";

static TITLE_PREFIX: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:porn comics 3d|porno-comics 3d|porn comic|porno comic|comic porno)\s+")
        .ok()
});

pub struct WPornComics {
    info: SourceInfo,
    lang: &'static str,
    base_url: &'static str,
    net: Net,
}

fn source_id(lang: &str) -> i64 {
    match lang {
        "de" => 1_810_187_643_746_473_865,
        "es" => 3_661_918_030_267_653_994,
        "pt-BR" => 3_749_483_823_976_324_570,
        _ => 2_555_495_058_304_439_161,
    }
}

fn base_url(lang: &str) -> &'static str {
    match lang {
        "de" => "https://de.wporncomics.com",
        "es" => "https://es.wporncomics.com",
        "pt-BR" => "https://pt.wporncomics.com",
        _ => "https://wporncomics.com",
    }
}

fn filter_hint(lang: &str) -> &'static str {
    match lang {
        "de" => "Tippe auf „Zurücksetzen“, um die Filter zu laden",
        "es" => "Pulse 'Restablecer' para cargar los filtros",
        "pt-BR" => "Toque em 'Redefinir' para carregar os filtros",
        _ => "Tap 'Reset' to load filters",
    }
}

impl WPornComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let lang: &'static str = match lang {
            "de" => "de",
            "es" => "es",
            "pt-BR" => "pt-BR",
            _ => "en",
        };
        Self {
            info: SourceInfo {
                id: source_id(lang),
                name: "W Porn Comics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("W Porn Comics ({})", lang.to_uppercase()),
                base_url: Some(base_url(lang).to_owned()),
                home_url: Some(base_url(lang).to_owned()),
            },
            lang,
            base_url: base_url(lang),
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.base_url, manga.url)
    }

    fn sort_key(path: &str, sort: i32, lang: &str) -> Option<&'static str> {
        let (views, likes) = if path == "search" || path == "studios" {
            ("prosmotr", if lang == "de" { "likely" } else { "like" })
        } else if lang == "de" && path.is_empty() {
            ("prosmotr", "likely")
        } else if lang == "de" {
            ("views", "likelyd_it")
        } else if lang == "es" {
            ("vistas", "liked_it")
        } else {
            ("views", "liked_it")
        };
        match sort {
            SORT_VIEWS => Some(views),
            SORT_LIKES => Some(likes),
            _ => None,
        }
    }

    fn list_url(&self, path: &str, page: i32, sort: i32, query: Option<(&str, &str)>) -> String {
        let mut url = format!("{}/", self.base_url);
        if !path.is_empty() {
            url.push_str(path);
            url.push('/');
        }
        let mut parameters = form_urlencoded::Serializer::new(String::new());
        if let Some((key, value)) = query {
            parameters.append_pair(key, value);
        }
        if let Some(sort) = Self::sort_key(path, sort, self.lang) {
            parameters.append_pair("sort", sort);
        }
        parameters.append_pair("page", &page.to_string());
        url.push('?');
        url.push_str(&parameters.finish());
        url
    }

    async fn fetch_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let item_sel = parse_selector("#ul-comix-set > li")?;
        let image_sel = parse_selector(".block-images-comix-set img")?;
        let mut mangas = Vec::new();
        for item in doc.select(&item_sel) {
            let Some(link) = element_children(item)
                .find(|candidate| {
                    candidate.value().name() == "h2"
                        && has_class(*candidate, "block-name-comix-set")
                })
                .and_then(|heading| child(heading, "a"))
            else {
                continue;
            };
            let thumbnail_url = item
                .select(&image_sel)
                .next()
                .map(|img| abs_url(&base, img, "data-src"));
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, link, "href")),
                title: Some(clean_title(&jsoup_text(link))),
                thumbnail_url,
                ..SManga::default()
            });
        }
        let next_sel = parse_selector("a.pstr_next")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_sel).next().is_some(),
        })
    }

    fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
        let heading_sel = parse_selector("h1.block-name-comix")?;
        let cover_sel = parse_selector(".block-images-comix img")?;
        let studio_sel = parse_selector("a[href*=\"/studios/\"]")?;
        let category_sel = parse_selector("a[href*=\"/categories/\"]")?;
        let tag_sel = parse_selector("a[href*=\"/tag_page/\"]")?;
        let info_sel = parse_selector("#foot-block-comix-category")?;
        let description_sel = parse_selector("#block-comix-grid .mini-description")?;
        let heading = doc
            .select(&heading_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing comic heading".to_owned()))?;
        let infos: Vec<scraper::ElementRef<'_>> = doc.select(&info_sel).collect();
        let author = joined_texts(infos.iter().flat_map(|info| info.select(&studio_sel)));
        let genres = joined_genres(
            infos.iter().flat_map(|info| info.select(&category_sel)),
            infos.iter().flat_map(|info| info.select(&tag_sel)),
        );
        let description = doc.select(&description_sel).next().and_then(|element| {
            let text = jsoup_text(element);
            let after = substring_after(&text, &heading).to_owned();
            MarkdownBuilder::default().description(Some(&after)).build()
        });
        Ok(SManga {
            title: Some(clean_title(&heading)),
            thumbnail_url: doc
                .select(&cover_sel)
                .next()
                .map(|img| abs_url(base, img, "data-src")),
            author,
            genre: genres,
            description,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            ..SManga::default()
        })
    }

    fn chapter_date(doc: &Html) -> i64 {
        let Ok(list_sel) = parse_selector("ul.comix-info > li") else {
            return 0;
        };
        let text = doc
            .select(&list_sel)
            .find(|item| jsoup_text(*item).contains("Date:"))
            .and_then(|item| child(item, "i"))
            .map(jsoup_text);
        parse_local_date(text.as_deref())
    }
}

fn joined_texts<'a>(elements: impl Iterator<Item = scraper::ElementRef<'a>>) -> Option<String> {
    let joined = elements.map(jsoup_text).collect::<Vec<_>>().join(", ");
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

fn joined_genres<'a>(
    categories: impl Iterator<Item = scraper::ElementRef<'a>>,
    tags: impl Iterator<Item = scraper::ElementRef<'a>>,
) -> Option<String> {
    let mut seen = HashSet::new();
    let mut texts = Vec::new();
    for text in categories.chain(tags).map(jsoup_text) {
        if seen.insert(text.to_lowercase()) {
            texts.push(text);
        }
    }
    let joined = texts.join(", ");
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

fn substring_after<'a>(text: &'a str, marker: &str) -> &'a str {
    text.split_once(marker).map_or(text, |(_, rest)| rest)
}

fn clean_title(title: &str) -> String {
    TITLE_PREFIX
        .as_ref()
        .map_or_else(|| title.to_owned(), |re| re.replace(title, "").into_owned())
}

fn sort_state(changes: &[FilterChange]) -> i32 {
    changes
        .iter()
        .find(|change| change.position == 1)
        .and_then(|change| change.select_state)
        .unwrap_or(SORT_VIEWS)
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
impl Source for WPornComics {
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
        self.fetch_list(&self.list_url("", page, SORT_VIEWS, None))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list(&self.list_url("", page, SORT_DATE, None))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = sort_state(filters);
        let tag = text_state(filters, 2);
        let studio = text_state(filters, 3);
        let url = if !query.trim().is_empty() {
            self.list_url("search", page, sort, Some(("q", query.trim())))
        } else if !tag.is_empty() {
            self.list_url("tag_page", page, sort, Some(("t", &tag)))
        } else if !studio.is_empty() {
            self.list_url("studios", page, sort, Some(("categori", &studio)))
        } else if is_best(filters) {
            self.list_url("zone", page, sort, Some(("go", "best")))
        } else {
            self.list_url("", page, sort, None)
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
        let (doc, base) = self.get_doc(&self.manga_url(&manga)).await?;
        let date_upload = Self::chapter_date(&doc);
        let mut details = Self::parse_details(&doc, &base)?;
        details.url.clone_from(&manga.url);
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![SChapter {
                url: manga.url,
                name: "Chapter".to_owned(),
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
        let manga_url = manga.map(|manga| self.manga_url(manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{}{}", self.base_url, chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self
            .get_doc(&format!("{}{}", self.base_url, chapter.url))
            .await?;
        let image_sel = parse_selector(
            "#block-image-slide a[rel=group] > img[data-src]:not([alt=\"Premium\"])",
        )?;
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
        assert_eq!(clean_title("Porno Comic T and G."), "T and G.");
        assert_eq!(clean_title("Demon Slayer"), "Demon Slayer");
    }

    #[test]
    fn sort_keys_follow_the_language_sites() {
        assert_eq!(
            WPornComics::sort_key("search", SORT_VIEWS, "en"),
            Some("prosmotr")
        );
        assert_eq!(
            WPornComics::sort_key("", SORT_VIEWS, "de"),
            Some("prosmotr")
        );
        assert_eq!(WPornComics::sort_key("", SORT_LIKES, "de"), Some("likely"));
        assert_eq!(WPornComics::sort_key("", SORT_VIEWS, "es"), Some("vistas"));
        assert_eq!(WPornComics::sort_key("", SORT_DATE, "en"), None);
    }

    fn source(lang: &str) -> WPornComics {
        WPornComics::new(lang, Net::Tape("unused".into()), Arc::new(|| 0))
    }

    #[test]
    fn list_url_orders_query_parameters_like_the_site() {
        assert_eq!(
            source("en").list_url("search", 2, SORT_VIEWS, Some(("q", "love"))),
            "https://wporncomics.com/search/?q=love&sort=prosmotr&page=2"
        );
        assert_eq!(
            source("de").list_url("", 1, SORT_VIEWS, None),
            "https://de.wporncomics.com/?sort=prosmotr&page=1"
        );
        assert_eq!(
            source("es").list_url("", 3, SORT_LIKES, None),
            "https://es.wporncomics.com/?sort=liked_it&page=3"
        );
    }

    #[test]
    fn substring_after_returns_the_whole_text_without_the_marker() {
        assert_eq!(substring_after("Title Body", "Title"), " Body");
        assert_eq!(substring_after("Body", "Title"), "Body");
    }
}
