#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use tokio::sync::Mutex;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
const BASE_URL: &str = "https://app.huakacomic.com";
pub struct HuakaComic {
    info: SourceInfo,
    net: Net,
    categories: Mutex<Vec<String>>,
    cursors: Mutex<VecDeque<(String, i32, String)>>,
}
impl HuakaComic {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 7_060_339_542_565_623_367,
                name: "花咔漫畫".into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("花咔漫畫 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.into()),
                home_url: Some(SITE.into()),
            },
            net,
            categories: Mutex::default(),
            cursors: Mutex::default(),
        }
    }
    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}
#[async_trait]
impl Source for HuakaComic {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }
    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, "comics?pageSize=25&sort=most_read").await
    }
    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, "comics?pageSize=25&sort=updated").await
    }
    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut cats = self.categories.lock().await;
        let mut out = vec![
            select(
                "排序",
                &["相关度", "最近更新", "最多阅读", "最多收藏", "最多点赞"],
            ),
            select("连载状态", &["全部", "连载中", "完结"]),
        ];
        if !cats.is_empty() {
            out.push(group("分类", cats.iter().map(String::as_str)));
        }
        out.push(group("语言", LANGS.iter().map(|p| p.1)));
        for name in ["标签（逗号分隔）", "汉化组（逗号分隔）"] {
            out.push(Filter::Text {
                name: name.into(),
                default: String::new(),
            });
        }
        if cats.is_empty() {
            out.push(Filter::Separator {
                name: String::new(),
            });
            out.push(Filter::Header {
                name: "Tap 'Reset' to load filters".into(),
            });
            if let Ok(data) = self.get::<Categories>("categories").await {
                *cats = data.categories.into_iter().map(|v| v.title).collect();
                drop(cats);
            }
        }
        Ok(out)
    }
    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && url.host_str() == Some("app.huakacomic.com")
            && let Some(key) = url
                .path()
                .split_once("/comics/")
                .and_then(|v| v.1.split('/').next())
        {
            let id = if key.len() == 24 && key.bytes().all(|b| b.is_ascii_hexdigit()) {
                Some(key.to_owned())
            } else if key
                .strip_prefix("HC")
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            {
                self.get::<Comics>(&format!("comic-search?query={key}"))
                    .await?
                    .comics
                    .into_iter()
                    .find(|c| c.hua_code == key)
                    .map(|c| c.id)
            } else {
                None
            };
            if let Some(id) = id {
                return Ok(MangasPage {
                    mangas: vec![self.details(&id).await?],
                    has_next_page: false,
                });
            }
        }
        let path = search_path(query, filters, &self.categories.lock().await[..]);
        self.list(page, &path).await
    }
    async fn manga_update(
        &self,
        mut manga: SManga,
        mut chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = memo(&manga.memo, "id")?.to_owned();
        if fetch_details {
            manga = self.details(&id).await?;
        }
        manga.initialized = true;
        if fetch_chapters {
            chapters = self
                .all::<Episode>(&format!("episodes?comicId={id}&sortOrder=desc&pageSize=25"))
                .await?
                .into_iter()
                .map(|item| SChapter {
                    url: item.id,
                    name: item.title,
                    date_upload: item
                        .created_at
                        .as_deref()
                        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                        .map_or(0, |t| t.timestamp_millis()),
                    chapter_number: -1.0,
                    memo: [("comicId".into(), item.comic_id.into())]
                        .into_iter()
                        .collect(),
                    ..SChapter::default()
                })
                .collect();
        }
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }
    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let items = self
            .all::<Media>(&format!(
                "comic-pages?episodeId={}&pageSize=25&mediaSize=read_hd",
                chapter.url
            ))
            .await?;
        Ok(items
            .into_iter()
            .enumerate()
            .map(|(i, p)| Page {
                index: i32::try_from(i).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(p.media_url),
                music_key: None,
            })
            .collect())
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|m| format!("{SITE}/comics/{}", m.url)),
            chapters
                .iter()
                .map(|c| {
                    Ok(Some(format!(
                        "{SITE}/comics/{}/episodes/{}",
                        memo(&c.memo, "comicId")?,
                        c.url
                    )))
                })
                .collect::<Result<_, SourceError>>()?,
        ))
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

const SITE: &str = "https://app.huakacomic.com/zh-CN";
const LANGS: &[(&str, &str)] = &[
    ("zh_cn", "简体中文"),
    ("zh_tw", "繁体中文"),
    ("ja", "日语"),
    ("ko", "韩语"),
    ("en", "英语"),
    ("other", "其他"),
];
fn memo<'a>(
    data: &'a serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<&'a str, SourceError> {
    data.get(key)
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| SourceError::Other(format!("Missing {key}")))
}
fn select(name: &str, values: &[&str]) -> Filter {
    Filter::Select {
        name: name.into(),
        values: values.iter().map(|s| (*s).into()).collect(),
        default: 0,
    }
}
fn group<'a>(name: &str, values: impl Iterator<Item = &'a str>) -> Filter {
    Filter::Group {
        name: name.into(),
        filters: values
            .map(|s| Filter::CheckBox {
                name: s.into(),
                default: false,
            })
            .collect(),
    }
}
fn search_path(query: &str, filters: &[FilterChange], cats: &[String]) -> String {
    let change = |position| filters.iter().rev().find(|f| f.position == position);
    let index = |pos| change(pos).and_then(|c| c.select_state).unwrap_or_default();
    let sort = match index(0) {
        1 => "latest",
        2 => "most_read",
        3 => "most_bookmarked",
        4 => "most_liked",
        _ if query.is_empty() => "most_read",
        _ => "relevance",
    };
    let mut args = url::form_urlencoded::Serializer::new(String::new());
    if !query.is_empty() {
        args.append_pair("query", query);
    }
    if let n @ (1 | 2) = index(1) {
        args.append_pair("finished", if n == 1 { "false" } else { "true" });
    }
    let lang = if cats.is_empty() { 2 } else { 3 };
    let checked = |pos, i| {
        filters
            .iter()
            .rev()
            .filter(|f| f.position == pos)
            .filter_map(|f| f.group_change.as_deref())
            .find(|f| usize::try_from(f.position) == Ok(i))
            .and_then(|f| f.check_box_state)
            == Some(true)
    };
    for (i, cat) in cats.iter().enumerate() {
        if checked(2, i) {
            args.append_pair("categories", cat);
        }
    }
    for (i, (code, _)) in LANGS.iter().enumerate() {
        if checked(lang, i) {
            args.append_pair("languages", code);
        }
    }
    for (pos, key) in [(lang + 1, "tags"), (lang + 2, "translationTeams")] {
        if let Some(text) = change(pos).and_then(|c| c.text_state.as_deref()) {
            for item in text
                .split([',', '，'])
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                args.append_pair(key, item);
            }
        }
    }
    let args = args.finish().replace('+', "%20");
    if args.is_empty() {
        format!("comics?pageSize=25&sort={sort}")
    } else {
        format!("comic-search?pageSize=25&sort={sort}&{args}")
    }
}
#[derive(Deserialize)]
struct Api<T> {
    data: T,
}
#[derive(Deserialize)]
struct Categories {
    categories: Vec<Category>,
}
#[derive(Deserialize)]
struct Category {
    title: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Comics {
    comics: Vec<Comic>,
    next_page_token: Option<String>,
}
#[derive(Deserialize)]
struct Details {
    comic: Comic,
    creator: Option<Creator>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Creator {
    display_name: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Comic {
    id: String,
    hua_code: String,
    title: String,
    authors: Vec<String>,
    description: Option<String>,
    translation_teams: Vec<String>,
    categories: Vec<String>,
    tags: Vec<String>,
    #[serde(default)]
    languages: Vec<String>,
    finished: bool,
    total_reads: Option<i64>,
    total_likes: Option<i64>,
    total_bookmarks: Option<i64>,
    thumbnail_url: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Batch<T> {
    #[serde(alias = "episodes", alias = "pages")]
    items: Vec<T>,
    next_page_token: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Episode {
    id: String,
    comic_id: String,
    title: String,
    created_at: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Media {
    media_url: String,
}
impl Comic {
    fn manga(self, creator: Option<&str>) -> SManga {
        let mut desc = ext_common::markdown::MarkdownDescription::default();
        let info = [
            (self.total_reads, "阅读"),
            (self.total_likes, "点赞"),
            (self.total_bookmarks, "收藏"),
        ]
        .into_iter()
        .filter_map(|(n, name)| n.map(|v| format!("{v} {name}")))
        .collect::<Vec<_>>()
        .join(" · ");
        desc.info(&info);
        if let Some(s) = &self.description {
            desc.description_text(s);
        }
        desc.field("花号", Some(&self.hua_code));
        desc.field("汉化组", Some(&self.translation_teams.join(", ")));
        desc.field("骑士", creator);
        let langs = self
            .languages
            .iter()
            .map(|s| LANGS.iter().find(|v| v.0 == s).map_or(s.as_str(), |v| v.1))
            .collect::<Vec<_>>()
            .join(", ");
        desc.field("语言", Some(&langs));
        let mut seen = HashSet::new();
        let genres = self
            .categories
            .iter()
            .chain(&self.tags)
            .filter(|s| seen.insert(*s))
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        SManga {
            extra_info: [
                ("花号", Some(self.hua_code.clone())),
                ("汉化组", Some(self.translation_teams.join(", "))),
                ("骑士", creator.map(str::to_owned)),
                ("语言", Some(langs)),
            ]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|s| !s.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.into(),
                        value,
                    })
            })
            .collect(),
            stats: ext_common::api::MangaStats {
                views: self.total_reads,
                likes: self.total_likes,
                followers: self.total_bookmarks,
            },
            genres: genres
                .split(", ")
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
            url: self.hua_code,
            title: Some(self.title),
            author: Some(self.authors.join(", ")).filter(|s| !s.is_empty()),
            thumbnail_url: self.thumbnail_url.map(|s| s.replace("_thumb.", "_read.")),
            description: desc.build(),
            genre: Some(genres).filter(|s| !s.is_empty()),
            status: if self.finished { 2 } else { 1 },
            memo: [("id".into(), self.id.into())].into_iter().collect(),
            ..SManga::default()
        }
    }
}
fn with_token(path: &str, token: &str) -> String {
    let param = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("pageToken", token)
        .finish();
    format!("{path}&{param}")
}
impl HuakaComic {
    async fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/api/bff/{path}")))
            .await?
            .success()?;
        serde_json::from_str::<Api<T>>(&response.text())
            .map(|v| v.data)
            .map_err(|e| SourceError::Other(e.to_string()))
    }
    async fn details(&self, id: &str) -> Result<SManga, SourceError> {
        let data: Details = self.get(&format!("comics/{id}")).await?;
        let mut manga = data
            .comic
            .manga(data.creator.as_ref().map(|c| c.display_name.as_str()));
        manga.initialized = true;
        Ok(manga)
    }
    async fn all<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<Vec<T>, SourceError> {
        let mut result = Vec::new();
        let mut url = path.to_owned();
        let mut seen = HashSet::new();
        loop {
            let batch: Batch<T> = self.get(&url).await?;
            result.extend(batch.items);
            let Some(token) = batch.next_page_token else {
                break;
            };
            url = with_token(path, &token);
            if !seen.insert(token) {
                return Err(SourceError::Other("Repeated pagination token".into()));
            }
        }
        Ok(result)
    }
    async fn list(&self, page: i32, path: &str) -> Result<MangasPage, SourceError> {
        let mut url = path.to_owned();
        let mut start = 1;
        if page > 1
            && let Some((_, p, token)) = self
                .cursors
                .lock()
                .await
                .iter()
                .find(|(s, p, _)| s == path && *p <= page)
        {
            url = with_token(path, token);
            start = *p;
        }
        for i in start..=page {
            let data: Comics = self.get(&url).await?;
            if let Some(token) = &data.next_page_token {
                url = with_token(path, token);
                let mut cursors = self.cursors.lock().await;
                cursors.retain(|(s, _, _)| s != path);
                cursors.push_front((path.into(), i.saturating_add(1), token.clone()));
                cursors.truncate(8);
            }
            if i == page {
                return Ok(MangasPage {
                    mangas: data.comics.into_iter().map(|c| c.manga(None)).collect(),
                    has_next_page: data.next_page_token.is_some(),
                });
            }
            if data.next_page_token.is_none() {
                break;
            }
        }
        Err(SourceError::Other("列表已失效，请刷新".into()))
    }
}
