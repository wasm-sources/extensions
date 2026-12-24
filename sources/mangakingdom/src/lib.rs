#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod filters;
mod html;
mod image;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use dto::HeaderResponse;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use html::{
    abs_url, detail_value, encode_query, jsoup_text, own_text, parse_selector,
    select_mandatory_text, select_text,
};
use scraper::{ElementRef, Html};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://comic.k-manga.jp";
const VIEWER_URL: &str = "https://bv.k-manga.jp/public/app/action/bd00.php";
const SOURCE_ID: i64 = 3_806_352_284_314_527_898;
const HIDE_LOCKED_PREF: &str = "hide_locked";

pub struct Mangakingdom {
    info: SourceInfo,
    net: Net,
    hide_locked: Mutex<bool>,
}

impl Mangakingdom {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Manga Kingdom".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Manga Kingdom ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            hide_locked: Mutex::new(false),
        }
    }

    fn hides_locked(&self) -> bool {
        self.hide_locked.lock().is_ok_and(|guard| *guard)
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn get_json<T: for<'de> Deserialize<'de>>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse response: {error}")))
    }

    fn manga_from_element(base: &Url, element: ElementRef<'_>) -> Result<SManga, SourceError> {
        let href = abs_url(base, element, "href")
            .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
        let parsed = Url::parse(&href)
            .map_err(|error| SourceError::Other(format!("invalid manga link: {error}")))?;
        let url = parsed
            .path_segments()
            .and_then(|mut segments| segments.nth(1))
            .map(str::to_owned)
            .ok_or_else(|| SourceError::Other("missing manga id".to_owned()))?;
        let title_selector = parse_selector(".book-list--title")?;
        let title = element
            .select(&title_selector)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let image_selector = parse_selector("img")?;
        let thumbnail_url = element
            .select(&image_selector)
            .next()
            .and_then(|image| abs_url(base, image, "src"));
        Ok(SManga {
            url,
            title: Some(title),
            thumbnail_url,
            ..SManga::default()
        })
    }

    async fn parse_list(
        &self,
        url: &str,
        item_selector: &str,
        has_next: bool,
    ) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_document(url).await?;
        let selector = parse_selector(item_selector)?;
        let mut mangas = Vec::new();
        for element in document.select(&selector) {
            mangas.push(Self::manga_from_element(&base, element)?);
        }
        let has_next_page = if has_next {
            document
                .select(&parse_selector(".paging--next")?)
                .next()
                .is_some()
        } else {
            false
        };
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn parse_details(document: &Html, base: &Url, manga: &SManga) -> Result<SManga, SourceError> {
        let title = select_mandatory_text(document, "h1.book-info--title span[itemprop=name]")?;
        let link_selector = parse_selector("a")?;
        let author = detail_value(document, "著者・作者")?.map(|value| {
            value
                .select(&link_selector)
                .map(own_text)
                .collect::<Vec<_>>()
                .join(", ")
        });
        let description = select_text(document, ".book-info--desc p[itemprop=description]")?
            .filter(|text| !text.is_empty());
        let genre = detail_value(document, "ジャンル")?.map(|value| {
            value
                .select(&link_selector)
                .map(jsoup_text)
                .collect::<Vec<_>>()
                .join(", ")
        });
        let completed = detail_value(document, "配信")?
            .and_then(|value| {
                let text = jsoup_text(value);
                (!text.is_empty()).then_some(text)
            })
            .is_some_and(|text| text.contains("完結"));
        let thumbnail_url = document
            .select(&parse_selector("img.book-info--img")?)
            .next()
            .and_then(|image| abs_url(base, image, "src"));
        Ok(SManga {
            url: manga.url.clone(),
            title: Some(title),
            author,
            description,
            genre,
            status: if completed { 2 } else { 1 },
            thumbnail_url,
            ..SManga::default()
        })
    }

    fn parse_chapters(
        &self,
        document: &Html,
        book: &str,
        book_title: &str,
    ) -> Result<Vec<SChapter>, SourceError> {
        let item_selector = parse_selector("ul.book-chapter li.book-chapter--target")?;
        let button_selector = parse_selector(".x-invoke-viewer--btn__selector")?;
        let chapter_selector = parse_selector(".book-chapter--item")?;
        let title_selector = parse_selector(".book-chapter--title a")?;
        let hide_locked = self.hides_locked();
        let mut chapters = Vec::new();
        for item in document.select(&item_selector) {
            let button = item.select(&button_selector).next();
            let is_sample = button.is_some_and(|button| {
                button
                    .value()
                    .classes()
                    .any(|class| class == "book-chapter--btn__sample")
            });
            let is_locked = button.is_none() || is_sample;
            if hide_locked && is_locked {
                continue;
            }
            let prefix = if is_sample {
                "🔒 (Preview) "
            } else if is_locked {
                "🔒 "
            } else {
                ""
            };
            let url = item
                .select(&chapter_selector)
                .next()
                .and_then(|element| element.value().attr("chapter-exid"))
                .ok_or_else(|| SourceError::Other("missing chapter id".to_owned()))?
                .to_owned();
            let title = item
                .select(&title_selector)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing chapter title".to_owned()))?;
            let read_type = button
                .and_then(|button| button.value().attr("data-chapter-readtype"))
                .unwrap_or("0")
                .to_owned();
            let mut memo = serde_json::Map::new();
            memo.insert(
                "book".to_owned(),
                serde_json::Value::String(book.to_owned()),
            );
            memo.insert("readType".to_owned(), serde_json::Value::String(read_type));
            chapters.push(SChapter {
                url,
                name: format!("{prefix}{}", title.replace(book_title, "").trim()),
                memo,
                ..SChapter::default()
            });
        }
        Ok(chapters)
    }

    fn last_page(document: &Html) -> Result<i32, SourceError> {
        let selector = parse_selector(".paging__title .paging--item")?;
        let last = document
            .select(&selector)
            .filter_map(|item| jsoup_text(item).parse::<i32>().ok())
            .max();
        Ok(last.unwrap_or(1))
    }

    fn viewer_url(chapter: &SChapter) -> Result<String, SourceError> {
        let book = chapter
            .memo
            .get("book")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| SourceError::Other("chapter memo has no book".to_owned()))?;
        let read_type = chapter
            .memo
            .get("readType")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| SourceError::Other("chapter memo has no read type".to_owned()))?;
        Ok(format!(
            "{BASE_URL}/viewer-launcher/3/1/{book}/pv/{}/1/{read_type}/0/0",
            chapter.url
        ))
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.hides_locked();
        vec![Preference::SwitchPreference {
            key: Some(HIDE_LOCKED_PREF.to_owned()),
            title: Some("Hide Locked Chapters".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: false,
        }]
    }

    async fn fetch_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn build_viewer_url(
    ticket: &str,
    name: &str,
    obfuid: &str,
    kind: &str,
    dk: Option<&str>,
) -> String {
    let mut url = format!(
        "{VIEWER_URL}?t={}&fn={}&o={}&type={}",
        encode_query(ticket),
        encode_query(name),
        encode_query(obfuid),
        encode_query(kind)
    );
    if let Some(dk) = dk {
        url.push_str("&dk=");
        url.push_str(&encode_query(dk));
    }
    url
}

fn query_parameter(url: &Url, key: &str) -> Result<String, SourceError> {
    url.query_pairs()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.into_owned())
        .ok_or_else(|| SourceError::Other(format!("viewer url has no {key}")))
}

#[async_trait]
impl Source for Mangakingdom {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filter_list())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(hide) = value
            && let Ok(mut guard) = self.hide_locked.lock()
        {
            *guard = hide;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.parse_list(
            &format!("{BASE_URL}/rank/"),
            ".book-list-ranking .book-list--item",
            false,
        )
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.parse_list(
            &filters::latest_url(page),
            ".book-list__new .book-list--item",
            true,
        )
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut state = filters::SearchState::new();
        for change in filters {
            state.apply(change);
        }
        let url = filters::search_url(page, query, &state);
        self.parse_list(&url, ".book-list-detail--box a.book-list--item", true)
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_url = format!("{BASE_URL}/title/{}/pv", manga.url);
        let (mut details, book_title, last_page, mut chapters) = {
            let (document, base) = self.get_document(&manga_url).await?;
            let book_title =
                select_mandatory_text(&document, "h1.book-info--title span[itemprop=name]")?;
            let details = Self::parse_details(&document, &base, &manga)?;
            if fetch_chapters {
                let last_page = Self::last_page(&document)?;
                let chapters = self.parse_chapters(&document, &manga.url, &book_title)?;
                (details, book_title, last_page, chapters)
            } else {
                (details, book_title, 1, chapters)
            }
        };
        if fetch_chapters {
            for page in 2..=last_page {
                let (document, _) = self
                    .get_document(&format!("{BASE_URL}/title/{}/pv/{page}", manga.url))
                    .await?;
                chapters.extend(self.parse_chapters(&document, &manga.url, &book_title)?);
            }
            chapters.sort_by_key(|chapter| std::cmp::Reverse(chapter_key(chapter)));
        }
        details.initialized = true;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}/title/{}/pv", manga.url));
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            chapter_urls.push(Some(Self::viewer_url(chapter)?));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let mut request = Request::get(Self::viewer_url(chapter)?);
        "HEAD".clone_into(&mut request.method);
        let response = self.net.send(request).await?.success()?;
        let viewer = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid viewer url: {error}")))?;
        let ticket = query_parameter(&viewer, "p0")?;
        let obfuid = query_parameter(&viewer, "p1")?;
        let header: HeaderResponse = self
            .get_json(&build_viewer_url(
                &ticket,
                "64kb_QVGA_h",
                &obfuid,
                "header",
                None,
            ))
            .await?;
        let HeaderResponse { content_infos, dk } = header;
        let mut pages = Vec::new();
        for content in content_infos {
            let content_url =
                build_viewer_url(&ticket, &content.name, &obfuid, "content", dk.as_deref());
            for scene in content.start_scene_no..=content.end_scene_no {
                pages.push(Page {
                    index: scene - 1,
                    url: String::new(),
                    image_url: Some(format!("{content_url}#{scene}")),
                    music_key: None,
                });
            }
        }
        Ok(pages)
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
        let raw_url = self.image_url(page).await?;
        let parsed = Url::parse(&raw_url).ok();
        let scene = parsed
            .as_ref()
            .and_then(Url::fragment)
            .and_then(|fragment| fragment.parse::<i32>().ok());
        let request_url = match parsed {
            Some(mut url) if scene.is_some() => {
                url.set_fragment(None);
                url.into()
            }
            _ => raw_url,
        };
        let response = self.net.send(Request::get(request_url)).await?.success()?;
        let fetched = match scene {
            Some(scene_no) => Fetched {
                content_type: "image/jpeg".to_owned(),
                body: image::descramble(&response.body, scene_no)?,
            },
            None => response.into_fetched(),
        };
        if let Some(sender) = progress {
            let _ = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_file(url).await
    }
}

fn chapter_key(chapter: &SChapter) -> i64 {
    chapter.url.parse().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewer_urls_carry_the_book_and_read_type() {
        let mut memo = serde_json::Map::new();
        memo.insert(
            "book".to_owned(),
            serde_json::Value::String("160599".to_owned()),
        );
        memo.insert(
            "readType".to_owned(),
            serde_json::Value::String("0".to_owned()),
        );
        let chapter = SChapter {
            url: "8".to_owned(),
            memo,
            ..SChapter::default()
        };
        assert_eq!(
            Mangakingdom::viewer_url(&chapter).unwrap(),
            "https://comic.k-manga.jp/viewer-launcher/3/1/160599/pv/8/1/0/0/0"
        );
    }

    #[test]
    fn viewer_content_urls_append_dk_only_when_present() {
        assert_eq!(
            build_viewer_url("tkt", "0", "obf", "header", None),
            "https://bv.k-manga.jp/public/app/action/bd00.php?t=tkt&fn=0&o=obf&type=header"
        );
        assert_eq!(
            build_viewer_url("tkt", "0", "obf", "content", Some("dk1")),
            "https://bv.k-manga.jp/public/app/action/bd00.php?t=tkt&fn=0&o=obf&type=content&dk=dk1"
        );
    }
}
