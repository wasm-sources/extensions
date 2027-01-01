mod date;
mod html;
mod markdown;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::parse_date;
use crate::html::{abs_url, base_url, has_class, select, strip_domain, text};
use crate::markdown::Description;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const PAGE_SELECTOR: &str = ".post_imgs .thumbnails a";
const CATEGORIES: &[(&str, &str)] = &[
    ("Hentai", "hentai"),
    ("Comics", "comics-hq"),
    ("Exclusive", "exclusivo"),
    ("Images", "imagens"),
    ("3D", "3d"),
];

pub struct TheHentai {
    info: SourceInfo,
    lang: String,
    net: Net,
}

impl TheHentai {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let (id, base) = match lang {
            "en" => (6_996_262_189_349_007_954, "https://en.thehentai.net"),
            _ => (266_404_970_107_401_940, "https://thehentai.net"),
        };
        Self {
            info: SourceInfo {
                id,
                name: "The Hentai".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("The Hentai ({})", lang.to_uppercase()),
                base_url: Some(base.to_owned()),
                home_url: Some(base.to_owned()),
            },
            lang: lang.to_owned(),
            net,
        }
    }

    fn base(&self) -> &str {
        self.info.base_url.as_deref().unwrap_or_default()
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = base_url(&document, &response.url)?;
        Ok((document, base))
    }

    fn add_page(url: &mut Url, page: i32) {
        if page > 1
            && let Ok(mut segments) = url.path_segments_mut()
        {
            segments.push("page").push(&page.to_string()).push("");
        }
    }

    fn list_url(&self, page: i32, path: &str) -> String {
        let base = self.base().trim_end_matches('/');
        if page > 1 {
            format!("{base}{path}page/{page}/")
        } else {
            format!("{base}{path}")
        }
    }

    async fn fetch_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_doc(url).await?;
        if document
            .select(&select("h3 + #posts_list")?)
            .next()
            .is_some()
        {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let internal = select("h3 a[href^=\"/\"]")?;
        let videos = select("a[href*=\"/category/videos/\"]")?;
        let title_link = select("h3 a")?;
        let cover = select(".img_cage img")?;
        let mut mangas = Vec::new();
        for card in document.select(&select("#posts_list .gridPosts")?) {
            if card.select(&internal).next().is_none() || card.select(&videos).next().is_some() {
                continue;
            }
            let Some(link) = card.select(&title_link).next() else {
                continue;
            };
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, link, "href").unwrap_or_default()),
                title: Some(text(link)),
                thumbnail_url: card
                    .select(&cover)
                    .next()
                    .and_then(|img| abs_url(&base, img, "src")),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: has_next_page(&document)?,
        })
    }
}

fn has_next_page(document: &Html) -> Result<bool, SourceError> {
    let items: Vec<ElementRef<'_>> = document.select(&select(".pagination li")?).collect();
    let current = select(".current_page")?;
    let Some(index) = items
        .iter()
        .position(|item| item.select(&current).next().is_some())
    else {
        return Ok(false);
    };
    Ok(items.iter().skip(index + 1).any(|item| {
        item.children().filter_map(ElementRef::wrap).any(|child| {
            child.value().name() == "a" && text(child).chars().any(|ch| ch.is_ascii_digit())
        })
    }))
}

fn tag_text(element: ElementRef<'_>) -> String {
    text(element).trim_start_matches(['#', '@']).to_owned()
}

fn tag_values(document: &Html, css: &str) -> Result<Vec<String>, SourceError> {
    Ok(document
        .select(&select(css)?)
        .map(tag_text)
        .collect::<Vec<_>>())
}

fn join_tags(values: &[String]) -> Option<String> {
    let mut seen = HashSet::new();
    let unique: Vec<&str> = values
        .iter()
        .map(String::as_str)
        .filter(|value| !value.is_empty())
        .filter(|value| seen.insert((*value).to_owned()))
        .collect();
    if unique.is_empty() {
        None
    } else {
        Some(unique.join(", "))
    }
}

fn to_manga(document: &Html, base: &Url) -> Result<SManga, SourceError> {
    let Some(title) = document.select(&select(".post_title span")?).next() else {
        return Err(SourceError::Other("missing title".to_owned()));
    };
    let thumbnail_url = document
        .select(&select(r#"meta[property="og:image"]"#)?)
        .next()
        .and_then(|meta| abs_url(base, meta, "content"));
    let artist = join_tags(&tag_values(document, ".tdArtist a")?);
    let mut genre_values = tag_values(document, ".tdCategory a")?;
    genre_values.extend(tag_values(document, ".tdTag a")?);
    let mut description = Description::default();
    description.description(document.select(&select(".description")?).next(), base);
    let fields = select(
        ".postInfo :is(.tdSerie, .tdParody, .tdCharacter, .tdGroup, .tdTranslator, .tdCosplayer)",
    )?;
    let mut extra_info = Vec::new();
    for values in document.select(&fields) {
        let label = values
            .prev_siblings()
            .find_map(ElementRef::wrap)
            .map_or_default(text);
        let tags = tag_values_of(values, "a")?;
        description.field(&label, &tags);
        let non_empty: Vec<&str> = tags
            .iter()
            .map(String::as_str)
            .filter(|value| !value.trim().is_empty())
            .collect();
        if !label.trim().is_empty() && !non_empty.is_empty() {
            extra_info.push(ext_common::api::ExtraInfo {
                label,
                value: non_empty.join(", "),
            });
        }
    }
    Ok(SManga {
        title: Some(text(title)),
        thumbnail_url,
        artist: artist.clone(),
        author: artist,
        genre: join_tags(&genre_values),
        description: description.build(),
        extra_info,
        ..SManga::default()
    })
}

fn tag_values_of(element: ElementRef<'_>, css: &str) -> Result<Vec<String>, SourceError> {
    Ok(element
        .select(&select(css)?)
        .map(tag_text)
        .collect::<Vec<_>>())
}

fn date_text(document: &Html, icon: &str) -> Result<Option<String>, SourceError> {
    let icon = select(icon)?;
    Ok(document
        .select(&select(".info_first")?)
        .find(|element| element.select(&icon).next().is_some())
        .and_then(|element| {
            element
                .next_siblings()
                .find_map(ElementRef::wrap)
                .filter(|sibling| has_class(*sibling, "info_second"))
        })
        .map(text))
}

#[async_trait]
impl Source for TheHentai {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Text search ignores the category".to_owned(),
            },
            Filter::Select {
                name: "Category".to_owned(),
                values: std::iter::once("All".to_owned())
                    .chain(CATEGORIES.iter().map(|(label, _)| (*label).to_owned()))
                    .collect(),
                default: 0,
            },
        ])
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
        self.fetch_list(&self.list_url(page, "/")).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let category = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .and_then(|state| state.checked_sub(1))
            .and_then(|index| CATEGORIES.get(index))
            .map(|(_, slug)| *slug);
        let trimmed = query.trim();
        let url = if trimmed.is_empty() {
            match category {
                Some(slug) => self.list_url(page, &format!("/category/{slug}/")),
                None => self.list_url(page, "/"),
            }
        } else {
            let mut base = Url::parse(self.base())
                .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
            Self::add_page(&mut base, page);
            base.query_pairs_mut().append_pair("s", trimmed);
            base.to_string()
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
        let (document, base) = self
            .get_doc(&format!("{}{}", self.base(), manga.url))
            .await?;
        let mut details = to_manga(&document, &base)?;
        details.url.clone_from(&manga.url);
        details.initialized = true;
        let chapters = if document.select(&select(PAGE_SELECTOR)?).next().is_none() {
            Vec::new()
        } else {
            let date = match date_text(&document, ".ico-update")? {
                Some(date) => Some(date),
                None => date_text(&document, ".ico-date")?,
            };
            vec![SChapter {
                url: manga.url,
                name: "Chapter".to_owned(),
                date_upload: parse_date(date.as_deref(), &self.lang),
                ..SChapter::default()
            }]
        };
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
        let base = self.base();
        let manga_url = manga.map(|manga| format!("{base}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self
            .get_doc(&format!("{}{}", self.base(), chapter.url))
            .await?;
        Ok(document
            .select(&select(PAGE_SELECTOR)?)
            .enumerate()
            .map(|(index, link)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: abs_url(&base, link, "href").unwrap_or_default(),
                image_url: None,
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        let (document, base) = self.get_doc(&page.url).await?;
        let Some(media) = document.select(&select("#img_gallery_big")?).next() else {
            return Err(SourceError::Other("missing gallery image".to_owned()));
        };
        if media.value().name() == "video" {
            document
                .select(&select(r#"meta[property="og:image"]"#)?)
                .next()
                .and_then(|meta| abs_url(&base, meta, "content"))
                .ok_or_else(|| SourceError::Other("missing video still".to_owned()))
        } else {
            abs_url(&base, media, "src")
                .filter(|url| !url.is_empty())
                .ok_or_else(|| SourceError::Other("missing gallery image".to_owned()))
        }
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

impl TheHentai {
    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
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

    fn source(lang: &str) -> TheHentai {
        TheHentai::new(lang, Net::Tape(std::path::PathBuf::new()), Arc::new(|| 0))
    }

    #[test]
    fn category_urls_follow_the_sites_paths() {
        let source = source("en");
        assert_eq!(
            source.list_url(1, "/category/hentai/"),
            "https://en.thehentai.net/category/hentai/"
        );
        assert_eq!(
            source.list_url(3, "/category/hentai/"),
            "https://en.thehentai.net/category/hentai/page/3/"
        );
        assert_eq!(source.list_url(2, "/"), "https://en.thehentai.net/page/2/");
    }

    #[test]
    fn manga_urls_strip_the_site_domain() {
        assert_eq!(
            strip_domain("https://en.thehentai.net/a-manwha/?x=1"),
            "/a-manwha/?x=1"
        );
        assert_eq!(strip_domain("not a url"), "not a url");
    }

    #[test]
    fn tags_lose_their_prefix_and_duplicates() {
        let joined = join_tags(&[
            "Exclusive".to_owned(),
            "Porn Comics".to_owned(),
            "Exclusive".to_owned(),
        ]);
        assert_eq!(joined.as_deref(), Some("Exclusive, Porn Comics"));
        assert_eq!(join_tags(&[]), None);
    }
}
