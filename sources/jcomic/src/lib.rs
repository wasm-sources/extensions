mod html;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::{FixedOffset, NaiveDateTime, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::Html;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{
    abs_url, doc_base_url, first_element_child, jsoup_text, last_element_child, parse_selector,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://jcomic.net";
const COOKIE: &str = "jcomic_access=verified_user";
const CATEGORIES: &[&str; 35] = &[
    "全彩",
    "長篇",
    "單行本",
    "同人",
    "短篇",
    "Cosplay",
    "歐美",
    "WEBTOON",
    "圓神領域",
    "碧藍幻想",
    "CG雜圖",
    "英語 ENG",
    "生肉",
    "純愛",
    "百合花園",
    "耽美花園",
    "偽娘哲學",
    "後宮閃光",
    "扶他樂園",
    "姐姐系",
    "妹妹系",
    "SM",
    "性轉換",
    "足の恋",
    "重口地帶",
    "人妻",
    "NTR",
    "強暴",
    "非人類",
    "艦隊收藏",
    "Love Live",
    "SAO 刀劍神域",
    "Fate",
    "東方",
    "禁書目錄",
];

static SIZE_REGEX: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\((\d+)\)").ok());

pub struct JComic {
    info: SourceInfo,
    net: Net,
}

impl JComic {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 7_044_663_852_863_780_949,
                name: "JComic".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("JComic ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn request(url: &str) -> Request {
        Request::get(url).header("Cookie", COOKIE)
    }

    fn is_expired_image(url: &str) -> bool {
        Url::parse(url)
            .ok()
            .and_then(|parsed| parsed.host_str().map(|host| host.starts_with("images.")))
            .unwrap_or(false)
            || url.contains("jcomic-content")
    }

    async fn get_response(&self, url: &str) -> Result<Response, SourceError> {
        let response = self.net.send(Self::request(url)).await?;
        if response.code == 403 && Self::is_expired_image(url) {
            return Err(SourceError::Io {
                host_unreachable: false,
            });
        }
        Ok(response)
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.get_response(url).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get_response(url).await?.success()?.into_fetched())
    }

    async fn browse(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        parse_manga_list(&doc, &base)
    }

    async fn get_details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let path = manga.url.replace("/page", "/eps");
        let (doc, base) = self.get_doc(&request_url(&path)?).await?;
        Ok(SManga {
            thumbnail_url: doc
                .select(&parse_selector(".col-md-6:nth-child(1) img")?)
                .next()
                .map(|image| abs_url(&base, image, "src")),
            ..SManga::default()
        })
    }

    async fn get_chapters(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let time = manga.memo.get("time").and_then(Value::as_i64).unwrap_or(0);
        if manga.url.contains("/page") {
            return Ok(vec![SChapter {
                url: manga.url.clone(),
                name: "单章节".to_owned(),
                date_upload: time,
                ..SChapter::default()
            }]);
        }
        let (doc, _base) = self.get_doc(&request_url(&manga.url)?).await?;
        let mut chapters: Vec<SChapter> = doc
            .select(&parse_selector(".col-md-6:nth-child(2) a")?)
            .map(|link| SChapter {
                url: link.attr("href").unwrap_or_default().to_owned(),
                name: jsoup_text(link),
                date_upload: time,
                ..SChapter::default()
            })
            .collect();
        chapters.reverse();
        Ok(chapters)
    }
}

fn request_url(path: &str) -> Result<String, SourceError> {
    Url::parse(&format!("{BASE_URL}{path}"))
        .map(Into::into)
        .map_err(|error| SourceError::Other(format!("invalid url {path}: {error}")))
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE_URL}{}", manga.url)
}

fn chapter_url(chapter: &SChapter) -> String {
    format!("{BASE_URL}{}", chapter.url)
}

fn parse_date(text: &str) -> i64 {
    let Ok(date) = NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M") else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(7 * 3600) else {
        return 0;
    };
    offset
        .from_local_datetime(&date)
        .single()
        .map_or(0, |value| value.timestamp_millis())
}

fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let cards = parse_selector(".container .col-lg-4")?;
    let tags_selector = parse_selector(".list-content > a")?;
    let date_selector = parse_selector(".comic-date")?;
    let title_selector = parse_selector(".comic-title")?;
    let image_selector = parse_selector("img")?;
    let mut mangas = Vec::new();
    for card in doc.select(&cards) {
        let Some(link) = first_element_child(card).filter(|child| child.value().name() == "a")
        else {
            continue;
        };
        let tags: Vec<_> = card.select(&tags_selector).skip(1).collect();
        let raw_date = card
            .select(&date_selector)
            .next()
            .map_or_default(|element| jsoup_text(element));
        let date_text = raw_date
            .split_once("最後更新: ")
            .map_or(raw_date.as_str(), |(_, rest)| rest);
        let name = card
            .select(&title_selector)
            .next()
            .map_or_default(jsoup_text);
        let mut description = None;
        let title = SIZE_REGEX.as_ref().map_or_else(
            || name.clone(),
            |regex| {
                regex
                    .replace_all(&name, |captures: &regex::Captures<'_>| {
                        description = Some(format!("共 {} 页\n", &captures[1]));
                        String::new()
                    })
                    .into_owned()
            },
        );
        let mut memo = Map::new();
        memo.insert("time".to_owned(), Value::from(parse_date(date_text)));
        mangas.push(SManga {
            url: link.attr("href").unwrap_or_default().to_owned(),
            title: Some(title),
            thumbnail_url: link
                .select(&image_selector)
                .next()
                .map(|image| abs_url(base, image, "src")),
            author: tags.first().map(|tag| jsoup_text(*tag)),
            genre: Some(
                tags.iter()
                    .skip(1)
                    .map(|tag| jsoup_text(*tag))
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            description,
            memo,
            initialized: true,
            ..SManga::default()
        });
    }
    let has_next_page = doc
        .select(&parse_selector(".pagination > li.active")?)
        .any(|active| !last_element_child(active));
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn search_type(state: usize) -> &'static str {
    match state {
        0 => "search",
        1 => "author",
        _ => "cat",
    }
}

fn push_segments(url: &mut Url, parts: &[&str]) -> Result<(), SourceError> {
    let mut segments = url
        .path_segments_mut()
        .map_err(|()| SourceError::Other("invalid base url".to_owned()))?;
    for part in parts {
        segments.push(part);
    }
    Ok(())
}

fn search_url(search: &str, query: &str, category: &str, page: i32) -> Result<String, SourceError> {
    let mut url = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    let page = page.to_string();
    let joined = if query.is_empty() {
        format!("cat/{category}/{page}")
    } else {
        format!("{search}/{query}/{page}")
    };
    let parts: Vec<&str> = joined.split('/').collect();
    push_segments(&mut url, &parts)?;
    Ok(url.to_string())
}

fn decode_locked(locked: &str) -> String {
    let trimmed = locked.strip_prefix("JCOMIC_TRAP_").unwrap_or(locked);
    let reversed: String = trimmed.chars().rev().collect();
    STANDARD
        .decode(reversed.as_bytes())
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .unwrap_or_default()
}

#[async_trait]
impl Source for JComic {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "搜索类型".to_owned(),
                values: vec!["默认".to_owned(), "作者".to_owned()],
                default: 0,
            },
            Filter::Select {
                name: "分类（搜索关键字时无效）".to_owned(),
                values: CATEGORIES
                    .iter()
                    .map(|category| (*category).to_owned())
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
        self.browse(&format!("{BASE_URL}/cat/%E9%9A%A8%E6%A9%9F/{page}"))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(&format!(
            "{BASE_URL}/cat/%E6%9C%80%E8%BF%91%E6%9B%B4%E6%96%B0/{page}"
        ))
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let states = [
            filters
                .iter()
                .find(|change| change.position == 0)
                .and_then(|change| change.select_state)
                .and_then(|value| usize::try_from(value).ok())
                .unwrap_or(0),
            filters
                .iter()
                .find(|change| change.position == 1)
                .and_then(|change| change.select_state)
                .and_then(|value| usize::try_from(value).ok())
                .unwrap_or(0),
        ];
        let search = search_type(states[0]);
        let category = CATEGORIES.get(states[1]).copied().unwrap_or(CATEGORIES[0]);
        self.browse(&search_url(search, query, category, page)?)
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut details = if fetch_details {
            self.get_details(&manga).await?
        } else {
            manga.clone()
        };
        details.initialized = true;
        let chapter_list = if fetch_chapters {
            self.get_chapters(&manga).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(manga_url),
            chapters
                .iter()
                .map(|chapter| Some(chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&request_url(&chapter.url)?).await?;
        Ok(doc
            .select(&parse_selector(".comic-thumb")?)
            .enumerate()
            .map(|(index, image)| {
                let locked = image.attr("data-locked").unwrap_or_default();
                let url = if locked.is_empty() {
                    let source = image.attr("data-src").unwrap_or_default();
                    if source.is_empty() {
                        abs_url(&base, image, "src")
                    } else {
                        abs_url(&base, image, "data-src")
                    }
                } else {
                    decode_locked(locked)
                };
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(url),
                    music_key: None,
                }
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
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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

    #[test]
    fn sizes_move_from_the_title_to_the_description() {
        let name = "みょんが二人になる話 (16)";
        let mut description = None;
        let title = SIZE_REGEX.as_ref().map_or_else(String::new, |regex| {
            regex
                .replace_all(name, |captures: &regex::Captures<'_>| {
                    description = Some(format!("共 {} 页\n", &captures[1]));
                    String::new()
                })
                .into_owned()
        });
        assert_eq!(title, "みょんが二人になる話 ");
        assert_eq!(description.as_deref(), Some("共 16 页\n"));
    }

    #[test]
    fn dates_use_the_recording_hosts_zone() {
        assert_eq!(parse_date("2022-12-22 12:45"), 1_671_687_900_000);
        assert_eq!(parse_date("not a date"), 0);
    }

    #[test]
    fn locked_images_are_reversed_base64() {
        let payload = STANDARD.encode(b"https://img.example/1.jpg");
        let reversed: String = payload.chars().rev().collect();
        assert_eq!(
            decode_locked(&format!("JCOMIC_TRAP_{reversed}")),
            "https://img.example/1.jpg"
        );
        assert_eq!(decode_locked("not base64"), "");
    }

    #[test]
    fn search_urls_split_segments_like_okhttp() {
        assert_eq!(
            search_url("search", "love", "全彩", 1).as_deref(),
            Ok("https://jcomic.net/search/love/1")
        );
        assert_eq!(
            search_url("cat", "", "全彩", 2).as_deref(),
            Ok("https://jcomic.net/cat/%E5%85%A8%E5%BD%A9/2")
        );
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
