#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    ChapterThumbnail, Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue,
    Preference, SChapter, SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::chapter_number_string;
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://capibaracomics.thecomicseries.com";
const SERIES_DOMAIN: &str = "thecomicseries.com";
const COMICFURY_URL: &str = "https://comicfury.com";
const IMAGE_HOST: &str = "img.comicfury.com";
const ACCOUNT_URL: &str = "https://comicfury.com/profile.php?username=Capibara_Comics";
const SINGLE_CHAPTER: &str = "archive";
const SOURCE_ID: i64 = 1_175_840_686_973_077_670;
const THUMBNAIL_ASPECT_RATIO: f64 = 200.0 / 142.0;

const UNKNOWN: i32 = 0;
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const CANCELLED: i32 = 5;
const ON_HIATUS: i32 = 6;

static WCID_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"wcid=(\d+)").ok());
static NUMBER_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[Nn][ºo°]\s*(\d+)").ok());

#[derive(Deserialize)]
struct ReaderResponseDto {
    data: Option<ReaderDataDto>,
}

#[derive(Deserialize)]
struct ReaderDataDto {
    #[serde(default)]
    html: String,
}

pub struct CapibaraComics {
    net: Net,
    _clock: Clock,
    info: SourceInfo,
}

impl CapibaraComics {
    #[must_use]
    pub fn new(net: Net, clock: Clock) -> Self {
        Self {
            net,
            _clock: clock,
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Capibara Comics (ComicFury)".to_owned(),
                lang: "es".to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: "Capibara Comics (ComicFury) (ES)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
        }
    }

    fn sub_url(slug: &str) -> String {
        format!("https://{}.{SERIES_DOMAIN}", slug.trim_start_matches('/'))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{}/", Self::sub_url(&manga.url))
    }

    fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
        let slug = memo_string(&chapter.memo, "slug")
            .ok_or_else(|| SourceError::Other("missing chapter slug".to_owned()))?;
        if chapter.url == SINGLE_CHAPTER {
            Ok(format!("{}/archive/", Self::sub_url(&slug)))
        } else {
            Ok(format!("{}/archive/{}", Self::sub_url(&slug), chapter.url))
        }
    }

    fn reader_api_url(wid: &str, comic_id: &str) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{COMICFURY_URL}/api.php"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut().append_pair(
            "url",
            &format!("webcomic/id/{wid}/comicid/{comic_id}/getonsitereadercomics"),
        );
        Ok(url.to_string())
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url, String), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let final_url = Url::parse(&response.url)
            .or_else(|_| Url::parse(url))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let text = response.text();
        Ok((Html::parse_document(&text), final_url, text))
    }

    async fn account_manga_list(&self) -> Result<Vec<SManga>, SourceError> {
        let (doc, base, _) = self.get_doc(ACCOUNT_URL).await?;
        let comic_sel = parse_selector("div.usercomic")?;
        let read_sel = parse_selector("a[href*='/read/']")?;
        let title_sel = parse_selector("a.pcomictitle")?;
        let avatar_sel =
            parse_selector("a.profile-webcomic-avatar img, img[src*='/comicavatars/']")?;

        let mut mangas = Vec::new();
        for comic in doc.select(&comic_sel) {
            let href = comic
                .select(&read_sel)
                .next()
                .and_then(|a| a.value().attr("href"))
                .ok_or_else(|| SourceError::Other("missing comic link".to_owned()))?;
            let slug = href
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_owned();
            let title = comic
                .select(&title_sel)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing comic title".to_owned()))?;
            let thumbnail_url = comic
                .select(&avatar_sel)
                .next()
                .and_then(|img| img.value().attr("src"))
                .and_then(|src| abs_url(&base, src));
            mangas.push(SManga {
                url: slug,
                title: Some(title),
                thumbnail_url,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                ..SManga::default()
            });
        }
        Ok(mangas)
    }

    async fn manga_details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let mut url = Url::parse(&format!("{COMICFURY_URL}/comicprofile.php"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut().append_pair("url", &manga.url);
        let (doc, base, _) = self.get_doc(url.as_str()).await?;

        let info_sel = parse_selector("div.profileinfobox")?;
        let authorname_sel = parse_selector("div.authorname")?;
        let avatar_sel = parse_selector("img[src*='/comicavatars/']")?;
        let banner_sel = parse_selector("div.comicbanner-small img")?;
        let category_sel = parse_selector("div.profilecategory")?;
        let pchead_sel = parse_selector("h2.pchead")?;
        let author_link_sel = parse_selector("a.authorname")?;
        let em_sel = parse_selector("em")?;
        let a_sel = parse_selector("a")?;

        let info = doc.select(&info_sel).next();
        let title = info
            .and_then(|el| el.select(&authorname_sel).next())
            .map(own_text)
            .filter(|text| !text.is_empty())
            .or_else(|| manga.title.clone());
        let thumbnail_url = doc
            .select(&avatar_sel)
            .next()
            .and_then(|img| img.value().attr("src"))
            .and_then(|src| abs_url(&base, src))
            .or_else(|| manga.thumbnail_url.clone());
        let banner = doc
            .select(&banner_sel)
            .next()
            .and_then(|img| img.value().attr("src"))
            .and_then(|src| abs_url(&base, src));

        let author = doc
            .select(&category_sel)
            .find(|cat| {
                cat.select(&pchead_sel)
                    .next()
                    .is_some_and(|head| jsoup_text(head).eq_ignore_ascii_case("Authors"))
            })
            .map(|cat| {
                cat.select(&author_link_sel)
                    .map(jsoup_text)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .filter(|text| !text.trim().is_empty());

        let mut desc = MarkdownDescription::default();
        if let Some(em_text) = info
            .and_then(|el| el.select(&em_sel).next())
            .map(jsoup_text)
            .filter(|text| !text.is_empty())
        {
            desc.description_text(&em_text);
        }

        let genres = meta_info(&doc, "Genre")?
            .map_or_default(|span| span.select(&a_sel).map(jsoup_text).collect());

        let status = match meta_info(&doc, "Activity status")?
            .map(|span| jsoup_text(span).to_lowercase())
            .as_deref()
        {
            Some("active") => ONGOING,
            Some("completed" | "finished") => COMPLETED,
            Some("on hiatus" | "hiatus") => ON_HIATUS,
            Some("discontinued" | "abandoned") => CANCELLED,
            _ => UNKNOWN,
        };

        Ok(SManga {
            url: manga.url.clone(),
            title,
            thumbnail_url,
            banner,
            author,
            description: desc.build(),
            genres,
            status,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            ..SManga::default()
        })
    }

    async fn chapter_list(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let slug = manga.url.clone();
        let archive_url = format!("{}/archive/", Self::sub_url(&slug));
        let (doc, base, raw_html) = self.get_doc(&archive_url).await?;
        let wid = WCID_RE
            .as_ref()
            .and_then(|re| re.captures(&raw_html))
            .and_then(|cap| cap.get(1))
            .map(|m| m.as_str().to_owned())
            .ok_or_else(|| SourceError::Other("missing wcid".to_owned()))?;

        let mut memo = Map::new();
        memo.insert("slug".to_owned(), Value::String(slug));
        memo.insert("wid".to_owned(), Value::String(wid));

        let block_sel = parse_selector("div.chapter")?;
        let title_sel = parse_selector("div.chapter-title a")?;
        let more_sel = parse_selector("div.chapter-more a")?;
        let cover_sel = parse_selector("div.chapter-cover img")?;

        let blocks: Vec<_> = doc.select(&block_sel).collect();
        if blocks.is_empty() {
            return Ok(vec![SChapter {
                url: SINGLE_CHAPTER.to_owned(),
                name: manga.title.clone().unwrap_or_default(),
                chapter_number: 1.0,
                number: Some("1".to_owned()),
                memo,
                ..SChapter::default()
            }]);
        }

        let mut chapters = Vec::with_capacity(blocks.len());
        for block in blocks.into_iter().rev() {
            let title_text = block
                .select(&title_sel)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing chapter title".to_owned()))?;
            let name = if title_text.is_empty() {
                manga.title.clone().unwrap_or_default()
            } else {
                title_text
            };
            let id = block
                .select(&more_sel)
                .next()
                .and_then(|a| a.value().attr("href"))
                .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_owned();
            let parsed_num = NUMBER_RE
                .as_ref()
                .and_then(|re| re.captures(&name))
                .and_then(|cap| cap.get(1))
                .and_then(|m| m.as_str().parse::<f64>().ok());
            let (chapter_number, number) = match parsed_num {
                Some(num) => {
                    #[expect(
                        clippy::as_conversions,
                        clippy::cast_possible_truncation,
                        reason = "SChapter stores f32"
                    )]
                    let f32_num = num as f32;
                    (f32_num, Some(chapter_number_string(num)))
                }
                None => (-1.0, None),
            };
            let thumbnail = block
                .select(&cover_sel)
                .next()
                .and_then(|img| img.value().attr("src"))
                .and_then(|src| abs_url(&base, src))
                .and_then(|url| ChapterThumbnail::clamped(url, THUMBNAIL_ASPECT_RATIO));

            chapters.push(SChapter {
                url: id,
                name,
                chapter_number,
                memo: memo.clone(),
                thumbnail,
                number,
                ..SChapter::default()
            });
        }
        Ok(chapters)
    }

    async fn image(&self, url: &str) -> Result<Fetched, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let content_type = response
            .header("content-type")
            .unwrap_or("image/jpeg")
            .to_owned();
        Ok(Fetched {
            body: response.body,
            content_type,
        })
    }
}

fn parse_selector(selector: &str) -> Result<Selector, SourceError> {
    Selector::parse(selector).map_err(|error| SourceError::Other(format!("{error:?}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs_url(base: &Url, raw: &str) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    base.join(raw).ok().map(|url| url.to_string())
}

fn memo_string(memo: &Map<String, Value>, key: &str) -> Option<String> {
    match memo.get(key)? {
        Value::String(text) => Some(text.clone()),
        Value::Number(num) => Some(num.to_string()),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
    }
}

fn meta_info<'a>(doc: &'a Html, label: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    let row_sel = parse_selector("div.user-metadata-small-info")?;
    let name_sel = parse_selector("span.infoname")?;
    let info_sel = parse_selector("span.info")?;
    let needle = label.to_lowercase();
    Ok(doc
        .select(&row_sel)
        .find(|row| {
            row.select(&name_sel)
                .next()
                .is_some_and(|el| jsoup_text(el).to_lowercase().starts_with(&needle))
        })
        .and_then(|row| row.select(&info_sel).next()))
}

#[async_trait]
impl Source for CapibaraComics {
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
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: self.account_manga_list().await?,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Other(
            "UnsupportedOperationException".to_owned(),
        ))
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let needle = query.to_lowercase();
        let mangas = self
            .account_manga_list()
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
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let updated_manga = if fetch_details {
            self.manga_details(&manga).await?
        } else {
            manga.clone()
        };
        let updated_chapters = if fetch_chapters {
            self.chapter_list(&manga).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            chapter_urls.push(Some(Self::chapter_url(chapter)?));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let slug = memo_string(&chapter.memo, "slug")
            .ok_or_else(|| SourceError::Other("missing chapter slug".to_owned()))?;
        let wid = memo_string(&chapter.memo, "wid")
            .ok_or_else(|| SourceError::Other("missing chapter wid".to_owned()))?;
        let (doc, _, _) = self.get_doc(&Self::chapter_url(chapter)?).await?;
        let link_sel = parse_selector("a[href*='/comics/pl/']")?;

        let mut seen = HashSet::new();
        let mut planches = Vec::new();
        for link in doc.select(&link_sel) {
            let Some(href) = link.value().attr("href") else {
                continue;
            };
            let Some((_, after)) = href.split_once("/comics/pl/") else {
                continue;
            };
            let comic_id = after.trim_end_matches('/').split('/').next().unwrap_or("");
            if !comic_id.is_empty() && seen.insert(comic_id.to_owned()) {
                planches.push(comic_id.to_owned());
            }
        }

        let mut pages = Vec::with_capacity(planches.len());
        for (index, comic_id) in planches.iter().enumerate() {
            let url = if index == 0 {
                format!("{}/comics/pl/{comic_id}/", Self::sub_url(&slug))
            } else {
                let anchor_index = ((index - 1) / 6) * 6;
                Self::reader_api_url(
                    &wid,
                    planches
                        .get(anchor_index)
                        .map_or(comic_id.as_str(), String::as_str),
                )?
            };
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: format!("{url}#{comic_id}"),
                image_url: None,
                music_key: None,
            });
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        let (url, comic_id) = page
            .url
            .split_once('#')
            .ok_or_else(|| SourceError::Other("missing comic id fragment".to_owned()))?;
        if url.contains("/api.php") {
            let response = self.net.send(Request::get(url)).await?.success()?;
            let dto: ReaderResponseDto = serde_json::from_str(&response.text())
                .map_err(|error| SourceError::Other(error.to_string()))?;
            let html = dto.data.map_or(String::new(), |data| data.html);
            let doc = Html::parse_fragment(&html);
            let base =
                Url::parse(COMICFURY_URL).map_err(|error| SourceError::Other(error.to_string()))?;
            let sel = parse_selector(&format!(
                "div.is--comic-page[data-comicid=\"{comic_id}\"] img[src*=\"{IMAGE_HOST}/comics/\"]"
            ))?;
            return doc
                .select(&sel)
                .next()
                .and_then(|img| img.value().attr("src"))
                .and_then(|src| abs_url(&base, src))
                .ok_or_else(|| SourceError::Other("missing reader image".to_owned()));
        }
        let (doc, base, _) = self.get_doc(url).await?;
        let sel = parse_selector(&format!(
            "#comicimage, div.comicimagewrap img, img[src*=\"{IMAGE_HOST}/comics/\"]"
        ))?;
        doc.select(&sel)
            .next()
            .and_then(|img| img.value().attr("src"))
            .and_then(|src| abs_url(&base, src))
            .ok_or_else(|| SourceError::Other("missing comic image".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.image(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.image(url).await
    }
}
