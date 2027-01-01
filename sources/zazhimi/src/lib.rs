#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.zazhimi.net";
const API_URL: &str = "https://android2026.zazhimi.net/api";
const SOURCE_ID: i64 = 6_466_445_276_541_048_432;
const USER_AGENT: &str = "ZaZhiMi_6.0.0";
const TYPE_LABELS: [&str; 6] = [
    "女装服饰",
    "美妆美发",
    "时尚男士",
    "娱乐明星",
    "手工制作",
    "居家生活",
];
const TYPE_IDS: [&str; 6] = ["6", "8", "9", "10", "127", "168"];
const BRAND_LABELS: [&str; 19] = [
    "全部",
    "BeasUp",
    "美的",
    "VoCE",
    "MAQUIA",
    "nail venus",
    "ageha",
    "NAIL MAX",
    "Nail Up",
    "ar",
    "TOMOTOMO",
    "CHOKiCHOKi",
    "springヘア&ビューティー",
    "美ST",
    "LDK the Beauty",
    "preppy",
    "Nail Ex",
    "HAIR MODE",
    "其他美容美甲画册",
];
const BRAND_IDS: [&str; 19] = [
    "", "36", "48", "51", "53", "65", "84", "109", "121", "149", "155", "178", "214", "357", "361",
    "386", "395", "400", "349",
];

#[derive(Deserialize)]
struct IndexResponse {
    new: Vec<NewItem>,
}

#[derive(Deserialize)]
struct ShowResponse {
    content: Vec<ShowItem>,
}

#[derive(Deserialize)]
struct SearchResponse {
    magazine: Vec<SearchItem>,
}

#[derive(Deserialize)]
struct NewItem {
    #[serde(rename = "magId")]
    id: String,
    #[serde(rename = "magName")]
    name: String,
    #[serde(rename = "magCover")]
    cover: String,
}

#[derive(Deserialize)]
struct ShowItem {
    #[serde(rename = "magId")]
    id: String,
    #[serde(rename = "magName")]
    name: String,
    #[serde(rename = "magPic")]
    pic: String,
}

#[derive(Deserialize)]
struct SearchItem {
    #[serde(rename = "magId")]
    id: String,
    #[serde(rename = "magName")]
    name: String,
    #[serde(rename = "magCover")]
    cover: Option<String>,
    #[serde(rename = "magDate")]
    date: Option<String>,
}

impl NewItem {
    fn to_manga(&self) -> SManga {
        SManga {
            title: Some(self.name.clone()),
            author: Some(first_word(&self.name).to_owned()),
            thumbnail_url: Some(self.cover.clone()),
            url: format!("/show.php?a={}", self.id),
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            ..SManga::default()
        }
    }
}

impl ShowItem {
    fn thumbnail(&self) -> String {
        self.pic.clone()
    }
}

impl SearchItem {
    fn to_manga(&self) -> SManga {
        let thumbnail_url = self.cover.clone().or_else(|| {
            self.date
                .as_ref()
                .map(|date| format!("https://img2020.zazhimi.net/aazzmpic-l/{date}001.jpg"))
        });
        SManga {
            title: Some(self.name.clone()),
            author: Some(first_word(&self.name).to_owned()),
            url: format!("/show.php?a={}", self.id),
            thumbnail_url,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            ..SManga::default()
        }
    }
}

pub struct Zazhimi {
    info: SourceInfo,
    net: Net,
}

fn first_word(value: &str) -> &str {
    value.split(' ').next().unwrap_or_default()
}

fn api_url() -> Result<Url, SourceError> {
    Url::parse(API_URL)
        .map_err(|error| SourceError::Other(format!("invalid api url {API_URL}: {error}")))
}

fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "筛选条件（搜索关键字时无效）".to_owned(),
        },
        Filter::Select {
            name: "分类".to_owned(),
            values: TYPE_LABELS
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "品牌".to_owned(),
            values: BRAND_LABELS
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            default: 0,
        },
    ]
}

fn select_state(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

fn selected_value<'a>(values: &'a [&str], state: usize) -> &'a str {
    values.get(state).copied().unwrap_or_default()
}

impl Zazhimi {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "杂志迷".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("杂志迷 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_json(&self, url: &str) -> Result<String, SourceError> {
        let response = self
            .net
            .send(Request::get(url).header("User-Agent", USER_AGENT))
            .await?
            .success()?;
        Ok(response.text())
    }

    async fn show(&self, url: &str) -> Result<Vec<ShowItem>, SourceError> {
        let body = self.get_json(url).await?;
        let response: ShowResponse = serde_json::from_str(&body)
            .map_err(|error| SourceError::Other(format!("invalid show response: {error}")))?;
        Ok(response.content)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url).header("User-Agent", USER_AGENT))
            .await?
            .success()?
            .into_fetched())
    }
}

#[async_trait]
impl Source for Zazhimi {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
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
        let body = self
            .get_json(&format!("{API_URL}/index.php?p={page}&s=20"))
            .await?;
        let response: IndexResponse = serde_json::from_str(&body)
            .map_err(|error| SourceError::Other(format!("invalid index response: {error}")))?;
        let mangas: Vec<SManga> = response.new.iter().map(NewItem::to_manga).collect();
        Ok(MangasPage {
            has_next_page: !mangas.is_empty(),
            mangas,
        })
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
        let mut url = api_url()?;
        if query.is_empty() {
            let kind = selected_value(&TYPE_IDS, select_state(filters, 1));
            let brand = selected_value(&BRAND_IDS, select_state(filters, 2));
            url.path_segments_mut()
                .map_err(|()| SourceError::Other("api url cannot hold segments".to_owned()))?
                .push("lists.php");
            url.query_pairs_mut()
                .append_pair("c", kind)
                .append_pair("m", brand)
                .append_pair("p", &page.to_string())
                .append_pair("s", "20");
        } else {
            url.path_segments_mut()
                .map_err(|()| SourceError::Other("api url cannot hold segments".to_owned()))?
                .push("search.php");
            url.query_pairs_mut()
                .append_pair("k", query)
                .append_pair("p", &page.to_string())
                .append_pair("s", "20");
        }
        let body = self.get_json(url.as_str()).await?;
        let response: SearchResponse = serde_json::from_str(&body)
            .map_err(|error| SourceError::Other(format!("invalid search response: {error}")))?;
        Ok(MangasPage {
            mangas: response.magazine.iter().map(SearchItem::to_manga).collect(),
            has_next_page: true,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let items = self.show(&format!("{API_URL}{}", manga.url)).await?;
        let item = items
            .first()
            .ok_or_else(|| SourceError::Other("内容解析为空！".to_owned()))?;
        let details = SManga {
            title: Some(item.name.clone()),
            author: Some(first_word(&item.name).to_owned()),
            thumbnail_url: Some(item.thumbnail()),
            url: format!("/show.php?a={}", item.id),
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            ..SManga::default()
        };
        let chapter = SChapter {
            url: format!("/show.php?a={}", item.id),
            name: "全本".to_owned(),
            number: Some("1".into()),
            chapter_number: 1.0,
            scanlator: None,
            date_upload: 0,
            memo: Map::new(),
            ..Default::default()
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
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
        let items = self.show(&format!("{API_URL}{}", chapter.url)).await?;
        Ok(items
            .iter()
            .enumerate()
            .map(|(index, item)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(item.thumbnail()),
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
    fn list_urls_carry_the_filter_values() {
        let mut url = api_url().unwrap();
        url.path_segments_mut().unwrap().push("lists.php");
        url.query_pairs_mut()
            .append_pair("c", "8")
            .append_pair("m", "")
            .append_pair("p", "1")
            .append_pair("s", "20");
        assert_eq!(
            url.as_str(),
            "https://android2026.zazhimi.net/api/lists.php?c=8&m=&p=1&s=20"
        );
    }

    #[test]
    fn search_urls_use_the_keyword() {
        assert_eq!(
            format!("{API_URL}/search.php?k=love&p=1&s=20"),
            "https://android2026.zazhimi.net/api/search.php?k=love&p=1&s=20"
        );
    }

    #[test]
    fn author_is_the_first_space_separated_word() {
        assert_eq!(first_word("GO OUT翻译版 27年1月号"), "GO");
        assert_eq!(first_word("TEST the BEST Beauty翻译版 27"), "TEST");
        assert_eq!(first_word("anan"), "anan");
    }

    #[test]
    fn search_items_fall_back_to_the_image_folder() {
        let item = SearchItem {
            id: "1".to_owned(),
            name: "anan 喵子LOVE".to_owned(),
            cover: None,
            date: Some("2605/anan 喵子LOVE/".to_owned()),
        };
        assert_eq!(
            item.to_manga().thumbnail_url.as_deref(),
            Some("https://img2020.zazhimi.net/aazzmpic-l/2605/anan 喵子LOVE/001.jpg")
        );
    }
}
