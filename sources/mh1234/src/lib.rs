#[cfg(target_arch = "wasm32")]
mod wasm;

mod html;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::Html;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{
    abs_url, abs_url_opt, doc_base_url, jsoup_text, own_text, parse_selector, strip_domain,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://m.wmh1234.com";
const SOURCE_ID: i64 = 7_895_725_080_195_720_063;
const MANGA_LIST_SELECTOR: &str = ".comic-card";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const STATUSES: &[(&str, &str)] = &[("全部", "0"), ("连载", "1"), ("完结", "2")];
const SORTS: &[(&str, &str)] = &[("最新", "id"), ("热门", "hits"), ("更新", "addtime")];

static REPLACE_URL_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"replace\(["'](https://.*?)["']"#).ok());

pub struct MH1234 {
    info: SourceInfo,
    net: Net,
}

impl MH1234 {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "漫画1234".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("漫画1234 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    fn manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
        let card_sel = parse_selector(MANGA_LIST_SELECTOR)?;
        let link_sel = parse_selector("a.comic-card__link")?;
        let title_sel = parse_selector(".comic-card__title")?;
        let image_sel = parse_selector("img.comic-card__image")?;
        let mut mangas = Vec::new();
        for card in doc.select(&card_sel) {
            let link = card
                .select(&link_sel)
                .next()
                .ok_or_else(|| SourceError::Other("missing .comic-card__link".to_owned()))?;
            let title = link
                .select(&title_sel)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing .comic-card__title".to_owned()))?;
            mangas.push(SManga {
                url: strip_domain(&abs_url(base, link, "href")),
                title: Some(title),
                thumbnail_url: link
                    .select(&image_sel)
                    .next()
                    .and_then(|image| abs_url_opt(base, image, "data-src")),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: has_next_page(doc)?,
        })
    }

    fn manga_details(doc: &Html, document_url: &Url) -> Result<SManga, SourceError> {
        let title_sel = parse_selector("#mintWorkTitle")?;
        let info_sel = parse_selector(".mint-work-info p")?;
        let tag_sel = parse_selector(".mint-tag")?;
        let intro_sel = parse_selector("#mintIntroPanel > div")?;
        let info: Vec<_> = doc.select(&info_sel).collect();
        let genre = info
            .get(1)
            .map(|el| own_text(*el).split(' ').collect::<Vec<_>>().join(", "));
        Ok(SManga {
            title: Some(
                doc.select(&title_sel)
                    .next()
                    .map_or_else(String::new, jsoup_text),
            ),
            author: info.first().map(|el| jsoup_text(*el)).map(|text| {
                text.strip_suffix(" 著")
                    .map_or_else(|| text.clone(), str::to_owned)
            }),
            genre,
            status: match info
                .get(1)
                .and_then(|el| el.select(&tag_sel).next())
                .map(jsoup_text)
                .as_deref()
            {
                Some("连载") => 1,
                Some("完结") => 2,
                _ => 0,
            },
            description: doc.select(&intro_sel).next().map(jsoup_text),
            url: strip_domain(document_url.as_str()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..SManga::default()
        })
    }

    fn chapter_list(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
        let chapter_sel = parse_selector(".mint-chapter-grid a")?;
        let anchors: Vec<_> = doc.select(&chapter_sel).collect();
        let total = anchors.len();
        Ok(anchors
            .into_iter()
            .enumerate()
            .filter_map(|(index, anchor)| {
                let title = own_text(anchor);
                if title.contains("APP") {
                    return None;
                }
                Some(SChapter {
                    url: strip_domain(&abs_url(base, anchor, "href")),
                    name: title,
                    chapter_number: f32::from(u16::try_from(total - index).unwrap_or(u16::MAX)),
                    ..SChapter::default()
                })
            })
            .collect())
    }

    async fn genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        let (doc, _) = self.get_doc(format!("{BASE_URL}/category/")).await?;
        let tag_sel = parse_selector("a.filter-tag")?;
        let mut genres: Vec<(String, String)> = Vec::new();
        for tag in doc.select(&tag_sel) {
            let name = jsoup_text(tag);
            let id = tag
                .attr("href")
                .map_or_default(|href| href.rsplit('/').next().unwrap_or_default().to_owned());
            match genres.iter_mut().find(|(existing, _)| *existing == name) {
                Some(slot) => slot.1 = id,
                None => genres.push((name, id)),
            }
        }
        Ok(genres)
    }

    fn list_url(page: i32, segments: &[&str]) -> String {
        let mut url = BASE_URL.to_owned();
        for segment in segments {
            url.push('/');
            url.push_str(segment);
        }
        if page > 1 {
            url.push_str("/page/");
            url.push_str(&page.to_string());
        }
        url
    }
}

fn has_next_page(doc: &Html) -> Result<bool, SourceError> {
    let link_sel = parse_selector(".pagination-wrapper a")?;
    Ok(doc.select(&link_sel).any(|link| {
        let text = jsoup_text(link);
        text.contains("下一页") || text.contains('>')
    }))
}

fn selected_value(changes: &[FilterChange], position: i32, options: &[(&str, &str)]) -> String {
    let index = changes
        .iter()
        .filter(|change| change.position == position)
        .find_map(|change| {
            change
                .select_state
                .and_then(|state| usize::try_from(state).ok())
        })
        .unwrap_or(0);
    options
        .get(index)
        .or_else(|| options.first())
        .map_or("", |(_, value)| *value)
        .to_owned()
}

#[async_trait]
impl Source for MH1234 {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "状态".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "排序".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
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
        let url = Self::list_url(page, &["category", "order", "hits"]);
        let (doc, base) = self.get_doc(url).await?;
        Self::manga_list(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Self::list_url(page, &["category", "order", "addtime"]);
        let (doc, base) = self.get_doc(url).await?;
        Self::manga_list(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = if query.trim().is_empty() {
            let genre_index = filters
                .iter()
                .filter(|change| change.position == 0)
                .find_map(|change| {
                    change
                        .select_state
                        .and_then(|state| usize::try_from(state).ok())
                })
                .unwrap_or(0);
            let genre = if genre_index > 0 {
                self.genres()
                    .await?
                    .get(genre_index)
                    .map_or_else(|| "0".to_owned(), |(_, id)| id.clone())
            } else {
                "0".to_owned()
            };
            let status = selected_value(filters, 1, STATUSES);
            let sort = selected_value(filters, 2, SORTS);
            Self::list_url(
                page,
                &[
                    "category", "tags", &genre, "finish", &status, "order", &sort,
                ],
            )
        } else {
            let mut url = format!("{BASE_URL}/search/{}", encode_path_segment(query));
            if page > 1 {
                url.push_str("/page/");
                url.push_str(&page.to_string());
            }
            url
        };
        let (doc, base) = self.get_doc(url).await?;
        Self::manga_list(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
        Ok(MangaUpdate {
            manga: Self::manga_details(&doc, &base)?,
            chapters: Self::chapter_list(&doc, &base)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let mut response: Response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", chapter.url)))
            .await?
            .success()?;
        if let Some(url) = redirect_url(&response) {
            response = self.net.send(Request::get(url)).await?.success()?;
        }
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        let image_sel = parse_selector("img.reader-image")?;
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

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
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

fn redirect_url(response: &Response) -> Option<String> {
    let peek = response.body.get(..response.body.len().min(10_240))?;
    let text = String::from_utf8_lossy(peek);
    REPLACE_URL_RE
        .as_ref()?
        .captures(&text)?
        .get(1)
        .map(|found| found.as_str().to_owned())
}

fn encode_path_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        let keep = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'.'
                    | b'_'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b':'
                    | b'@'
            );
        if keep {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_urls_only_add_the_page_after_the_first() {
        assert_eq!(
            MH1234::list_url(1, &["category", "order", "hits"]),
            "https://m.wmh1234.com/category/order/hits"
        );
        assert_eq!(
            MH1234::list_url(2, &["category", "order", "hits"]),
            "https://m.wmh1234.com/category/order/hits/page/2"
        );
        assert_eq!(
            MH1234::list_url(3, &["category", "tags", "17", "finish", "0", "order", "id"]),
            "https://m.wmh1234.com/category/tags/17/finish/0/order/id/page/3"
        );
    }

    #[test]
    fn selected_values_fall_back_to_the_first_option() {
        let options = &[("全部", "0"), ("连载", "1")];
        assert_eq!(selected_value(&[], 0, options), "0");
        assert_eq!(picker(0, 1), "1");
        assert_eq!(picker(0, 9), "0");
    }

    fn picker(position: i32, state: i32) -> String {
        let changes = vec![FilterChange {
            position,
            select_state: Some(state),
            check_box_state: None,
            text_state: None,
            tri_state: None,
            sort_state: None,
            group_change: None,
        }];
        selected_value(&changes, 0, &[("全部", "0"), ("连载", "1")])
    }

    #[test]
    fn search_queries_are_encoded_as_path_segments() {
        assert_eq!(encode_path_segment("love"), "love");
        assert_eq!(encode_path_segment("a b"), "a%20b");
        assert_eq!(encode_path_segment("恋爱"), "%E6%81%8B%E7%88%B1");
    }

    #[test]
    fn redirects_are_read_from_the_first_part_of_the_body() {
        let response = Response {
            code: 200,
            url: "https://m.example/comic/1/2.html".to_owned(),
            headers: Vec::new(),
            body: br#"<script>location.replace("https://reader.example/r/abc");</script>"#.to_vec(),
        };
        assert_eq!(
            redirect_url(&response).as_deref(),
            Some("https://reader.example/r/abc")
        );
    }
}
