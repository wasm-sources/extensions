mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::fmt::Write as _;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::NaiveDateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::{Net, Request};
use regex::Regex;
use scraper::Html;
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, document_base, jsoup_text, parse_selector, select_first};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 4_813_607_224_462_392_957;
const BASE_URL: &str = "https://www.dingmanhua.com";
const BASE_HOST: &str = "www.dingmanhua.com";
const HEADER_NOTE: &str = "关键词搜索时不使用筛选";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const CARD_SELECTOR: &str = ".manga-card, .update-item, .all-rank-winner, .all-rank-row, .rank-row";

static MANGA_ID: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^/(?:comic|chapter)/(\d+)").ok());
static PAGE_COUNT: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"var num ?=eval\("(\d+)"\)"#).ok());
static PAGE_FOLDER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"var pasd = "(.+)""#).ok());

#[derive(Clone)]
struct FilterGroup {
    name: String,
    key: String,
    options: Vec<(String, String)>,
}

#[derive(Deserialize)]
struct ChapterListDto {
    data: ChapterDataDto,
}

#[derive(Deserialize)]
struct ChapterDataDto {
    chapters: Option<Vec<ChapterDto>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterDto {
    id: i64,
    content_id: i64,
    chapter_name: String,
    created_at: String,
}

pub struct DingManhua {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    filter_groups: Mutex<Option<Vec<FilterGroup>>>,
}

impl DingManhua {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "顶漫画".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("顶漫画 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            filter_groups: Mutex::new(None),
        }
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = document_base(&document, &response.url)?;
        Ok((document, base))
    }

    async fn get_manga_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_document(url).await?;
        let card_sel = parse_selector(CARD_SELECTOR)?;
        let link_sel = parse_selector("a")?;
        let img_sel = parse_selector("img")?;
        let mut seen = HashSet::new();
        let mut mangas = Vec::new();
        for card in document.select(&card_sel) {
            let cover = card
                .select(&img_sel)
                .next()
                .ok_or_else(|| SourceError::Other("missing cover img".to_owned()))?;
            let link = if card.value().name() == "a" {
                card
            } else {
                card.select(&link_sel)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?
            };
            let href = abs_url(&base, link, "href");
            let parsed = Url::parse(&href)
                .map_err(|error| SourceError::Other(format!("invalid url {href}: {error}")))?;
            let id = parsed
                .path_segments()
                .and_then(Iterator::last)
                .unwrap_or_default()
                .trim_end_matches(".html")
                .to_owned();
            if seen.insert(id.clone()) {
                mangas.push(SManga {
                    url: id,
                    title: Some(cover.attr("alt").unwrap_or_default().to_owned()),
                    thumbnail_url: cover.attr("data-src").map(str::to_owned),
                    ..SManga::default()
                });
            }
        }
        let next_sel = parse_selector("a.pagination-btn[href]")?;
        let has_next_page = document
            .select(&next_sel)
            .any(|el| jsoup_text(el).contains("下一页"));
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn get_manga_details(&self, id: &str) -> Result<SManga, SourceError> {
        let url = format!("{BASE_URL}/comic/{id}.html");
        let (document, base) = self.get_document(&url).await?;
        let category = select_first(&document, ".breadcrumb a[href*=category]")?.map(jsoup_text);
        let title_el = select_first(&document, "#mangaTitle")?
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let thumbnail_url = select_first(&document, "#mangaCover")?
            .and_then(|el| el.attr("src").map(str::to_owned));
        let author = select_first(&document, "#mangaAuthor")?.map(jsoup_text);
        let status = match select_first(&document, ".meta-status span:not(.meta-label)")?
            .map(jsoup_text)
            .as_deref()
        {
            Some("连载中") => 1,
            Some("已完结") => 2,
            _ => 0,
        };
        let original_language = match category.as_deref() {
            Some("日本漫画") => Some("ja".to_owned()),
            Some("韩国漫画") => Some("ko".to_owned()),
            Some("大陆漫画" | "港台漫画") => Some("zh".to_owned()),
            _ => None,
        };
        let description = select_first(&document, "#mangaDescription")?.and_then(|el| {
            let mut md = MarkdownDescription::default();
            md.description_html(&el.inner_html(), base.as_str(), true);
            md.build()
        });
        let tag_sel = parse_selector("#mangaTags .tag")?;
        let mut genres = Vec::new();
        if let Some(cat) = category {
            genres.push(cat);
        }
        genres.extend(document.select(&tag_sel).map(jsoup_text));
        Ok(SManga {
            url: id.to_owned(),
            title: Some(jsoup_text(title_el)),
            thumbnail_url,
            author,
            status,
            original_language,
            description,
            genres,
            initialized: true,
            ..SManga::default()
        })
    }

    async fn get_chapter_list(&self, id: &str) -> Result<Vec<SChapter>, SourceError> {
        let url = format!("{BASE_URL}/comic/{id}");
        let request = Request::post(url, Vec::new())
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(request).await?.success()?;
        let dto: ChapterListDto = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let chapters = dto
            .data
            .chapters
            .unwrap_or_default()
            .into_iter()
            .map(|ch| SChapter {
                url: format!("{}-{}", ch.content_id, ch.id),
                name: ch.chapter_name.trim().to_owned(),
                date_upload: parse_utc_datetime(&ch.created_at),
                number: Some("nan".to_owned()),
                ..SChapter::default()
            })
            .collect();
        Ok(chapters)
    }

    async fn load_filter_groups(&self) -> Result<Vec<FilterGroup>, SourceError> {
        if let Some(cached) = self
            .filter_groups
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
        {
            return Ok(cached);
        }
        let (document, base) = self.get_document(&format!("{BASE_URL}/sort")).await?;
        let mut groups = Vec::new();
        for (name, key) in [("分类", "category"), ("标签", "tag")] {
            let sel = parse_selector(&format!("#{key}Options a"))?;
            let mut options = Vec::new();
            for link in document.select(&sel) {
                let href = abs_url(&base, link, "href");
                if let Ok(parsed) = Url::parse(&href)
                    && let Some((_, val)) = parsed.query_pairs().find(|(k, _)| k == key)
                {
                    options.push((jsoup_text(link), val.into_owned()));
                }
            }
            groups.push(FilterGroup {
                name: name.to_owned(),
                key: key.to_owned(),
                options,
            });
        }
        if let Ok(mut guard) = self.filter_groups.lock() {
            *guard = Some(groups.clone());
        }
        Ok(groups)
    }

    fn build_filters(groups: Option<&[FilterGroup]>) -> Vec<Filter> {
        let mut filters = vec![Filter::Header {
            name: HEADER_NOTE.to_owned(),
        }];
        if let Some(groups) = groups {
            for group in groups {
                filters.push(Filter::Select {
                    name: group.name.clone(),
                    values: group
                        .options
                        .iter()
                        .map(|(label, _)| label.clone())
                        .collect(),
                    default: 0,
                });
            }
        } else {
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: FILTER_HINT.to_owned(),
            });
        }
        filters
    }
}

fn parse_utc_datetime(text: &str) -> i64 {
    NaiveDateTime::parse_from_str(text.trim(), "%Y-%m-%d %H:%M:%S")
        .map_or(0, |dt| dt.and_utc().timestamp_millis())
}

fn uri_encode_allow_colon_slash(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'_'
            | b'-'
            | b'!'
            | b'.'
            | b'~'
            | b'\''
            | b'('
            | b')'
            | b'*'
            | b':'
            | b'/' => out.push(char::from(*byte)),
            _ => {
                let _written = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn resolve_manga_id(raw_url: &str) -> Option<String> {
    let url = Url::parse(raw_url).ok()?;
    if url.host_str() != Some(BASE_HOST) {
        return None;
    }
    let captures = MANGA_ID.as_ref()?.captures(url.path())?;
    captures.get(1).map(|m| m.as_str().to_owned())
}

#[async_trait]
impl Source for DingManhua {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.get_manga_list(&format!("{BASE_URL}/hot")).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_manga_list(&format!("{BASE_URL}/new?page={page}"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let trimmed = query.trim();
        let mut url =
            Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        if trimmed.is_empty() {
            url.set_path("/sort");
            let groups = self.load_filter_groups().await.unwrap_or_default();
            let mut pairs = url.query_pairs_mut();
            for (idx, group) in groups.iter().enumerate() {
                let pos = i32::try_from(idx + 1).unwrap_or(i32::MAX);
                let state = filters
                    .iter()
                    .find(|change| change.position == pos)
                    .and_then(|change| change.select_state)
                    .and_then(|s| usize::try_from(s).ok())
                    .unwrap_or(0);
                if let Some((_, val)) = group.options.get(state) {
                    pairs.append_pair(&group.key, val);
                }
            }
            pairs.append_pair("page", &page.to_string());
        } else {
            url.set_path("/search");
            url.query_pairs_mut()
                .append_pair("query", trimmed)
                .append_pair("page", &page.to_string());
        }
        self.get_manga_list(url.as_str()).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(groups) = self
            .filter_groups
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
        {
            return Ok(Self::build_filters(Some(&groups)));
        }
        let filters = Self::build_filters(None);
        let _preload = self.load_filter_groups().await;
        Ok(filters)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let updated_manga = if fetch_details {
            self.get_manga_details(&manga.url).await?
        } else {
            manga.clone()
        };
        let updated_chapters = if fetch_chapters {
            self.get_chapter_list(&manga.url).await?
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
        let manga_url = manga.map(|item| format!("{BASE_URL}/comic/{}.html", item.url));
        let chapter_urls = chapters
            .iter()
            .map(|ch| Some(format!("{BASE_URL}/chapter/{}.html", ch.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{BASE_URL}/chapter/{}.html", chapter.url);
        let (document, _) = self.get_document(&url).await?;
        let script_sel = parse_selector("script")?;
        let script = document
            .select(&script_sel)
            .map(|el| el.text().collect::<String>())
            .find(|text| text.contains("var pasd"))
            .ok_or_else(|| SourceError::Other("missing reader script".to_owned()))?;
        let count_re = PAGE_COUNT
            .as_ref()
            .ok_or_else(|| SourceError::Other("invalid page count regex".to_owned()))?;
        let count = count_re
            .captures(&script)
            .and_then(|c| c.get(1))
            .and_then(|m| m.as_str().parse::<usize>().ok())
            .ok_or_else(|| SourceError::Other("missing page count".to_owned()))?;
        let folder_re = PAGE_FOLDER
            .as_ref()
            .ok_or_else(|| SourceError::Other("invalid page folder regex".to_owned()))?;
        let raw_folder = folder_re
            .captures(&script)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str())
            .ok_or_else(|| SourceError::Other("missing page folder".to_owned()))?;
        let folder = uri_encode_allow_colon_slash(raw_folder);
        let mut pages = Vec::with_capacity(count);
        for idx in 0..count {
            let index =
                i32::try_from(idx).map_err(|error| SourceError::Other(error.to_string()))?;
            pages.push(Page {
                index,
                url: String::new(),
                image_url: Some(format!("{folder}{}.webp", idx + 1)),
                music_key: None,
            });
        }
        Ok(pages)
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _sent = sender.send(100).await;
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

    async fn set_preference(
        &self,
        _index: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(resolve_manga_id(url).is_some())
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let id = resolve_manga_id(url).ok_or(SourceError::NotFound)?;
        let manga = self.get_manga_details(&id).await?;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }
}
