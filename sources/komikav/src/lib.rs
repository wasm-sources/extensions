mod html;
mod markdown;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{
    abs_url, doc_base_url, jsoup_text, own_text, parse_selector, strip_domain, whole_text,
};
use crate::markdown::escape_markdown;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://komikav.net";
const SOURCE_ID: i64 = 7_875_815_514_004_535_629;
const PAGE_SIZE: usize = 18;
const SITE_PAGES_PER_PAGE: i32 = 3;

const TYPE_OPTIONS: &[(&str, Option<&str>)] = &[
    ("Any", None),
    ("Manga", Some("manga")),
    ("Manhwa", Some("manhwa")),
    ("Manhua", Some("manhua")),
];

const FILTER_HINT: &str = "Filters are ignored when searching by text; genre wins over type";

pub struct KomikAV {
    info: SourceInfo,
    net: Net,
    now: Clock,
    genres: Mutex<Option<Vec<(String, String)>>>,
}

impl KomikAV {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Komik AV".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Komik AV ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            genres: Mutex::new(None),
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    fn site_url(segments: &[&str]) -> Result<Url, SourceError> {
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        let mut path = url
            .path_segments_mut()
            .map_err(|()| SourceError::Other("base url cannot hold paths".to_owned()))?;
        for segment in segments {
            path.push(segment);
        }
        path.push("");
        drop(path);
        Ok(url)
    }

    fn page_url(mut url: Url, page: i32) -> String {
        let site_page = page * SITE_PAGES_PER_PAGE;
        url.query_pairs_mut()
            .append_pair("page", &site_page.to_string());
        url.into()
    }

    async fn manga_list(&self, url: Url, page: i32) -> Result<MangasPage, SourceError> {
        let site_page = page * SITE_PAGES_PER_PAGE;
        let (doc, base) = self.get_doc(Self::page_url(url, page)).await?;
        let card_sel = parse_selector(r#"a.relative.overflow-hidden[href^="/manga/"]"#)?;
        let lazy_sel = parse_selector("img.lazyimage")?;
        let img_sel = parse_selector("img")?;
        let mut seen: HashSet<String> = HashSet::new();
        let mut mangas = Vec::new();
        for card in doc.select(&card_sel) {
            if card.select(&lazy_sel).next().is_none() {
                continue;
            }
            let img = card
                .select(&img_sel)
                .next()
                .ok_or_else(|| SourceError::Other("missing manga card image".to_owned()))?;
            let url = strip_domain(&abs_url(&base, card, "href"));
            if !seen.insert(url.clone()) {
                continue;
            }
            mangas.push(SManga {
                url,
                title: Some(img.attr("alt").unwrap_or("").to_owned()),
                artist: None,
                author: None,
                description: None,
                genre: None,
                status: 0,
                thumbnail_url: Some(abs_url(&base, img, "data-src")),
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo: Map::new(),
                ..Default::default()
            });
        }
        let has_next_page = mangas.len() >= usize::try_from(site_page).unwrap_or(0) * PAGE_SIZE;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str()
            != Url::parse(BASE_URL)
                .ok()
                .and_then(|u| u.host_str().map(str::to_owned))
                .as_deref()
        {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().into_iter().flatten().collect();
        if segments.first() != Some(&"manga") {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let path = format!("/manga/{slug}/");
        let (doc, _base) = self.get_doc(format!("{BASE_URL}{path}")).await?;
        let mut manga = Self::empty_manga(&path);
        manga = Self::parse_details(&doc, manga)?;
        Ok(Some(manga))
    }

    fn empty_manga(url: &str) -> SManga {
        SManga {
            url: url.to_owned(),
            title: None,
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            thumbnail_url: None,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }

    fn parse_details(doc: &Html, mut manga: SManga) -> Result<SManga, SourceError> {
        let title_sel = parse_selector("h1.font-kghappy")?;
        if let Some(title) = doc.select(&title_sel).next() {
            manga.title = Some(jsoup_text(title));
        }
        let image_sel = parse_selector(r#"meta[property="og:image"]"#)?;
        if let Some(meta) = doc.select(&image_sel).next() {
            manga.thumbnail_url = Some(meta.attr("content").unwrap_or("").to_owned());
        }
        manga.author = Some(Self::authors(doc)?);
        let type_sel = parse_selector("div.rounded-l-full")?;
        let manga_type = doc.select(&type_sel).next().map(jsoup_text);
        let genre_sel = parse_selector(r#"a[href^="/tax/genre/"]"#)?;
        manga.original_language = manga_type
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned);
        let mut genres: Vec<String> = manga_type.into_iter().collect();
        genres.extend(doc.select(&genre_sel).map(jsoup_text));
        manga.genre = Some(genres.join(", "));
        let status_sel = parse_selector("div.rounded-r-full")?;
        manga.status = match doc
            .select(&status_sel)
            .next()
            .map(|el| jsoup_text(el).to_lowercase())
            .as_deref()
        {
            Some("on-going") => 1,
            Some("end") => 2,
            _ => 0,
        };
        let synopsis_sel = parse_selector("div.mt-4.w-full > p")?;
        manga.description = doc
            .select(&synopsis_sel)
            .next()
            .map(whole_text)
            .map(|text| text.replace("&#x20;", ""))
            .map(|text| escape_markdown(text.trim()))
            .filter(|text| !text.trim().is_empty());
        Ok(manga)
    }

    fn authors(doc: &Html) -> Result<String, SourceError> {
        let p_sel = parse_selector("p")?;
        let mut found = Vec::new();
        for paragraph in doc.select(&p_sel) {
            let Some(parent) = paragraph.parent().and_then(scraper::ElementRef::wrap) else {
                continue;
            };
            let children: Vec<scraper::ElementRef<'_>> = parent
                .children()
                .filter_map(scraper::ElementRef::wrap)
                .collect();
            let position = children
                .iter()
                .position(|child| *child == paragraph)
                .unwrap_or(0);
            let labelled = children
                .get(..position)
                .ok_or_else(|| SourceError::Other("invalid children index".to_owned()))?
                .iter()
                .any(|child| {
                    child.value().name() == "p"
                        && own_text(*child).to_lowercase().contains("author")
                });
            if labelled {
                found.push(jsoup_text(paragraph));
            }
        }
        Ok(found.join(", "))
    }

    fn parse_chapters(&self, doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
        let chapter_sel = parse_selector(r#"div.overflow-y-auto > a[href*="/chapter-"]"#)?;
        let name_sel = parse_selector("p")?;
        let date_sel = parse_selector("p.text-xs")?;
        let mut chapters = Vec::new();
        for link in doc.select(&chapter_sel) {
            let name = link
                .select(&name_sel)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
            let date_upload = link
                .select(&date_sel)
                .next()
                .map(jsoup_text)
                .map_or(0, |text| self.parse_relative_date(&text));
            chapters.push(SChapter {
                url: strip_domain(&abs_url(base, link, "href")),
                name,
                chapter_number: -1.0,
                scanlator: None,
                date_upload,
                memo: Map::new(),
                ..Default::default()
            });
        }
        Ok(chapters)
    }

    fn parse_relative_date(&self, text: &str) -> i64 {
        let parts: Vec<&str> = text.split(' ').collect();
        let Some(value) = parts.first().and_then(|part| part.parse::<i64>().ok()) else {
            return 0;
        };
        let unit_ms = match parts.get(1) {
            Some(&"dtk") => 1000,
            Some(&"mnt") => 60_000,
            Some(&"jam") => 3_600_000,
            Some(&"hari") => 86_400_000,
            Some(&"mgg") => 7 * 86_400_000,
            Some(&"bln") => 28 * 86_400_000,
            Some(&"thn") => 336 * 86_400_000,
            _ => return 0,
        };
        (self.now)().saturating_sub(value.saturating_mul(unit_ms))
    }

    async fn fetch_genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        let (doc, _) = self.get_doc(format!("{BASE_URL}/tax/genre/")).await?;
        let link_sel = parse_selector(r#"a[href^="/tax/genre/"]"#)?;
        let mut genres: Vec<(String, String)> = Vec::new();
        for link in doc.select(&link_sel) {
            let href = link.attr("href").unwrap_or("");
            let slug = href
                .strip_prefix("/tax/genre/")
                .unwrap_or(href)
                .trim_matches('/');
            let slug = slug.to_owned();
            let name = jsoup_text(link);
            if let Some(existing) = genres.iter_mut().find(|(known, _)| *known == slug) {
                existing.1 = name;
            } else {
                genres.push((slug, name));
            }
        }
        Ok(genres)
    }

    fn cached_genres(&self) -> Option<Vec<(String, String)>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    fn base_filters() -> Vec<Filter> {
        vec![
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
            Filter::Select {
                name: "Type".to_owned(),
                values: TYPE_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ]
    }

    fn unavailable_filters() -> Vec<Filter> {
        let mut filters = Self::base_filters();
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        });
        filters
    }

    fn genre_filters(genres: &[(String, String)]) -> Vec<Filter> {
        let mut filters = Self::base_filters();
        if !genres.is_empty() {
            let mut values = vec!["Any".to_owned()];
            values.extend(genres.iter().map(|(_, name)| name.clone()));
            filters.push(Filter::Select {
                name: "Genre".to_owned(),
                values,
                default: 0,
            });
        }
        filters
    }

    fn select_state(filters: &[FilterChange], position: i32) -> Option<usize> {
        filters
            .iter()
            .find(|change| change.position == position)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
    }

    fn type_value(filters: &[FilterChange]) -> Option<String> {
        let state = Self::select_state(filters, 1)?;
        TYPE_OPTIONS
            .get(state)
            .and_then(|(_, value)| value.map(str::to_owned))
    }

    fn genre_value(&self, filters: &[FilterChange]) -> Option<String> {
        let state = Self::select_state(filters, 2)?;
        let genres = self.cached_genres()?;
        if state == 0 {
            return None;
        }
        genres.get(state - 1).map(|(slug, _)| slug.clone())
    }

    async fn url_search(&self, query: &str) -> Result<Option<MangasPage>, SourceError> {
        let Ok(url) = Url::parse(query) else {
            return Ok(None);
        };
        if !matches!(url.scheme(), "http" | "https") {
            return Ok(None);
        }
        Ok(Some(match self.manga_by_url(&url).await? {
            Some(manga) => MangasPage {
                mangas: vec![manga],
                has_next_page: false,
            },
            None => MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            },
        }))
    }
}

#[async_trait]
impl Source for KomikAV {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(Self::genre_filters(&genres));
        }
        let loaded = self.fetch_genres().await;
        if let Ok(mut guard) = self.genres.lock()
            && let Ok(genres) = loaded
        {
            *guard = Some(genres);
        }
        Ok(Self::unavailable_filters())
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
        self.manga_list(Self::site_url(&["popular"])?, page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(Self::site_url(&[])?, page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(result) = self.url_search(query).await? {
            return Ok(result);
        }
        let genre = self.genre_value(filters);
        let manga_type = Self::type_value(filters);
        let trimmed = query.trim();
        let url = if !trimmed.is_empty() {
            Self::site_url(&["search", trimmed])?
        } else if let Some(genre) = genre {
            Self::site_url(&["tax", "genre", &genre])?
        } else if let Some(manga_type) = manga_type {
            Self::site_url(&["type", &manga_type])?
        } else {
            Self::site_url(&["comic-list"])?
        };
        self.manga_list(url, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
        let mut details = Self::parse_details(&doc, manga)?;
        details.initialized = true;
        let chapters = self.parse_chapters(&doc, &base)?;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        let image_sel = parse_selector("img.imgku:not(.langsungload)")?;
        Ok(doc
            .select(&image_sel)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, img, "src")),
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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

    fn source(now: i64) -> KomikAV {
        KomikAV::new("id", Net::Tape("unused".into()), Arc::new(move || now))
    }

    #[test]
    fn info_matches_the_extension() {
        let source = source(0);
        assert_eq!(source.info().id, SOURCE_ID);
        assert_eq!(source.info().display_name, "Komik AV (ID)");
        assert!(source.info().supports_latest);
    }

    #[test]
    fn relative_dates_follow_the_site_units() {
        let now = 1_796_556_332_905;
        let source = source(now);
        assert_eq!(
            source.parse_relative_date("4 hari lalu"),
            now - 4 * 86_400_000
        );
        assert_eq!(
            source.parse_relative_date("2 mgg lalu"),
            now - 14 * 86_400_000
        );
        assert_eq!(
            source.parse_relative_date("2 thn lalu"),
            now - 672 * 86_400_000
        );
        assert_eq!(
            source.parse_relative_date("3 jam lalu"),
            now - 3 * 3_600_000
        );
        assert_eq!(
            source.parse_relative_date("9 bln lalu"),
            now - 252 * 86_400_000
        );
        assert_eq!(source.parse_relative_date("baru saja"), 0);
        assert_eq!(source.parse_relative_date(""), 0);
    }

    #[test]
    fn list_pages_ask_for_three_site_pages() {
        let url = KomikAV::site_url(&["popular"]).unwrap();
        assert_eq!(
            KomikAV::page_url(url, 2),
            "https://komikav.net/popular/?page=6"
        );
        let url = KomikAV::site_url(&[]).unwrap();
        assert_eq!(KomikAV::page_url(url, 1), "https://komikav.net/?page=3");
    }

    #[test]
    fn search_and_list_paths_match_the_site() {
        assert_eq!(
            KomikAV::site_url(&["search", "love"]).unwrap().as_str(),
            "https://komikav.net/search/love/"
        );
        assert_eq!(
            KomikAV::site_url(&["tax", "genre", "action"])
                .unwrap()
                .as_str(),
            "https://komikav.net/tax/genre/action/"
        );
        assert_eq!(
            KomikAV::site_url(&["comic-list"]).unwrap().as_str(),
            "https://komikav.net/comic-list/"
        );
    }
}
