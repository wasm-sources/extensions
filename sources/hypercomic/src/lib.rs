#[cfg(target_arch = "wasm32")]
mod wasm;

mod html;
mod markdown;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{
    abs_url, doc_base_url, form_encode, jsoup_text, own_text, selector, strip_domain,
};
use crate::markdown::Builder as MarkdownBuilder;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://play.hypercomic.io";
const CDN_URL: &str = "https://d2gfgyilxd7m0r.cloudfront.net/";
const SOURCE_ID: i64 = 793_310_137_619_152_855;
const ALL_DAYS: i64 = 7;
const SERIES_PATHS: [&str; 2] = ["episode", "episodeview"];

const DAYS: [(&str, i64); 6] = [
    ("All", ALL_DAYS),
    ("Monday", 1),
    ("Tuesday", 2),
    ("Wednesday", 3),
    ("Thursday", 4),
    ("Friday", 5),
];

static EPISODE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?:viewPage|webtoonpay)\('([0-9]+)'").ok());
static TOTAL_PAGE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"totalPage\s*=\s*([0-9]+)").ok());

#[derive(Deserialize)]
struct Browse {
    totalpage: i64,
    data: Vec<BrowseItem>,
}

#[derive(Deserialize)]
struct BrowseItem {
    #[serde(rename = "CONT_IDX")]
    id: Option<String>,
    #[serde(rename = "TITLE")]
    title: Option<String>,
    #[serde(rename = "THUMBNAIL")]
    thumbnail: Option<String>,
}

impl BrowseItem {
    fn to_manga(&self) -> Result<Option<SManga>, SourceError> {
        let Some(id) = self.id.as_deref() else {
            return Ok(None);
        };
        let title = self
            .title
            .as_deref()
            .ok_or_else(|| SourceError::Other("missing item title".to_owned()))?;
        Ok(Some(SManga {
            url: format!("/Webtoon/episode/{id}/1/"),
            title: Some(title.trim().to_owned()),
            thumbnail_url: self
                .thumbnail
                .as_ref()
                .map(|thumb| format!("{CDN_URL}{thumb}")),
            ..SManga::default()
        }))
    }
}

pub struct Hypercomic {
    info: SourceInfo,
    net: Net,
}

fn weekday(changes: &[FilterChange]) -> i64 {
    let state = changes
        .iter()
        .find(|change| change.position == 1)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|state| *state < DAYS.len())
        .unwrap_or(0);
    DAYS.get(state).unwrap_or(&DAYS[0]).1
}

fn list_item(link: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let title = link
        .select(&selector(".title")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing list title".to_owned()))?;
    let thumbnail = link
        .select(&selector("img")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    Ok(SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title: Some(jsoup_text(title)),
        thumbnail_url: thumbnail,
        ..SManga::default()
    })
}

fn parse_details(document: &Html, base: &Url, manga: &SManga) -> Result<SManga, SourceError> {
    let title = document
        .select(&selector(".contents_wrap .text-xl")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing series title".to_owned()))?;
    let author = document
        .select(&selector(".contents_wrap p.font-light")?)
        .next()
        .map(jsoup_text);
    let mut genres = Vec::new();
    for link in document.select(&selector(".contents_wrap a[href=\"#\"]")?) {
        genres.push(jsoup_text(link));
    }
    let images = selector(".contents_wrap img")?;
    let thumbnail = manga.thumbnail_url.clone().or_else(|| {
        document
            .select(&images)
            .next()
            .map(|image| abs_url(base, image, "src"))
    });
    let (description, publisher) = description(document)?;
    Ok(SManga {
        url: manga.url.clone(),
        title: Some(jsoup_text(title)),
        author,
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        genres,
        thumbnail_url: thumbnail,
        description,
        extra_info: [("Publisher", publisher)]
            .into_iter()
            .filter_map(|(label, value)| {
                Some(ext_common::api::ExtraInfo {
                    label: label.into(),
                    value: value.filter(|v| !v.trim().is_empty())?,
                })
            })
            .collect(),
        initialized: true,
        ..SManga::default()
    })
}

fn description(document: &Html) -> Result<(Option<String>, Option<String>), SourceError> {
    let Some(info) = document.select(&selector(".info_text")?).next() else {
        return Ok((None, None));
    };
    let mut paragraphs = Vec::new();
    for child in info.children().filter_map(ElementRef::wrap) {
        if jsoup_text(child) == "Details" {
            break;
        }
        if child.value().name() == "p" {
            paragraphs.push(jsoup_text(child));
        }
    }
    let strongs = selector("strong")?;
    let publisher = info
        .select(&selector("p")?)
        .find(|paragraph| {
            paragraph
                .select(&strongs)
                .next()
                .is_some_and(|strong| jsoup_text(strong) == "Publisher")
        })
        .map(own_text);
    let text = paragraphs.join("\n\n");
    let mut builder = MarkdownBuilder::new();
    builder
        .description(Some(&text))
        .field("Publisher", publisher.as_deref());
    Ok((builder.build(), publisher))
}

fn page_count(document: &Html) -> Result<i64, SourceError> {
    let script = document
        .select(&selector("script")?)
        .map(|script| script.text().collect::<String>())
        .find(|data| data.contains("function goPage"))
        .ok_or_else(|| SourceError::Other("missing page script".to_owned()))?;
    let captures = TOTAL_PAGE_RE
        .as_ref()
        .and_then(|regex| regex.captures(&script))
        .ok_or_else(|| SourceError::Other("missing totalPage".to_owned()))?;
    captures
        .get(1)
        .and_then(|capture| capture.as_str().parse::<i64>().ok())
        .ok_or_else(|| SourceError::Other("invalid totalPage".to_owned()))
}

fn chapters_of(document: &Html, series_id: &str) -> Result<Vec<SChapter>, SourceError> {
    let titles = selector(".title")?;
    document
        .select(&selector(".webtoon_list_type_06 a")?)
        .map(|link| {
            let onclick = link.attr("onclick").unwrap_or_default();
            let episode = EPISODE_RE
                .as_ref()
                .and_then(|regex| regex.captures(onclick))
                .and_then(|captures| captures.get(1))
                .map(|capture| capture.as_str())
                .ok_or_else(|| SourceError::Other("missing episode id".to_owned()))?;
            let title = link
                .select(&titles)
                .next()
                .ok_or_else(|| SourceError::Other("missing episode title".to_owned()))?;
            let locked = onclick.contains("webtoonpay");
            let name = jsoup_text(title);
            Ok(SChapter {
                url: format!("/Webtoon/episodeview/{series_id}/{episode}/1/1/asc"),
                content_access: if locked {
                    ext_common::api::ContentAccess::Locked
                } else {
                    ext_common::api::ContentAccess::Open
                },
                name: if locked { format!("🔒 {name}") } else { name },
                memo: if locked {
                    Map::from_iter([("locked".to_owned(), Value::Bool(true))])
                } else {
                    Map::new()
                },
                ..SChapter::default()
            })
        })
        .collect()
}

impl Hypercomic {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "HYPERCOMIC".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("HYPERCOMIC ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base))
    }

    async fn browse(&self, page: i32, weekday: i64) -> Result<MangasPage, SourceError> {
        let request = Request::get(format!(
            "{BASE_URL}/Webtoon?page={page}&vtype=ajax&weekday={weekday}&lang=en"
        ))
        .header("X-Requested-With", "XMLHttpRequest");
        let body = self.net.send(request).await?.success()?.text();
        let result: Browse =
            serde_json::from_str(&body).map_err(|error| SourceError::Other(error.to_string()))?;
        let mangas = result
            .data
            .iter()
            .filter_map(|item| item.to_manga().transpose())
            .collect::<Result<Vec<_>, SourceError>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: i64::from(page) < result.totalpage,
        })
    }

    async fn search_body(&self, query: &str) -> Result<(Html, Url), SourceError> {
        let body = format!("searchval={}", form_encode(query.trim()));
        let request = Request::post(format!("{BASE_URL}/Webtoon/searchlist"), body.into_bytes())
            .header("Content-Type", "application/x-www-form-urlencoded");
        let response = self.net.send(request).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base))
    }

    pub async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let segments: Vec<&str> = url.path_segments().into_iter().flatten().collect();
        if segments.first() != Some(&"Webtoon")
            || !segments
                .get(1)
                .is_some_and(|path| SERIES_PATHS.contains(path))
        {
            return Ok(None);
        }
        let Some(id) = segments.get(2).and_then(|id| id.parse::<i64>().ok()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/Webtoon/episode/{id}/1/"),
            ..SManga::default()
        };
        let update = self.manga_update(manga, Vec::new(), true, false).await?;
        Ok(Some(update.manga))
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
impl Source for Hypercomic {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Text search ignores the day".to_owned(),
            },
            Filter::Select {
                name: "Day".to_owned(),
                values: DAYS.iter().map(|(name, _)| (*name).to_owned()).collect(),
                default: 0,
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (document, base) = self
            .get_doc(&format!("{BASE_URL}/Webtoon/searchlist"))
            .await?;
        let mangas = document
            .select(&selector("ul.search_list > li > a")?)
            .map(|link| list_item(link, &base))
            .collect::<Result<Vec<_>, SourceError>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, ALL_DAYS).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            return self.browse(page, weekday(filters)).await;
        }
        let (document, base) = self.search_body(query).await?;
        let mangas = document
            .select(&selector("#searchcont > li > a")?)
            .map(|link| list_item(link, &base))
            .collect::<Result<Vec<_>, SourceError>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = manga.url.split('/').nth(3).unwrap_or_default().to_owned();
        let (details, planned) = {
            let (document, base) = self
                .get_doc(&format!("{BASE_URL}/Webtoon/episode/{id}/1/"))
                .await?;
            let details = parse_details(&document, &base, &manga)?;
            let planned = if fetch_chapters {
                Some((chapters_of(&document, &id)?, page_count(&document)?))
            } else {
                None
            };
            (details, planned)
        };
        let chapters = match planned {
            None => chapters,
            Some((first_page, pages)) => {
                let mut all = first_page;
                for page in 2..=pages {
                    let (document, _) = self
                        .get_doc(&format!(
                            "{BASE_URL}/Webtoon/episode/{id}/{page}/2/asc?vtype=ajax"
                        ))
                        .await?;
                    all.extend(chapters_of(&document, &id)?);
                }
                all.reverse();
                all
            }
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
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        if chapter
            .memo
            .get("locked")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            return Ok(Vec::new());
        }
        let (document, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        Ok(document
            .select(&selector(".webtoon_view img")?)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "src")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or(SourceError::Unsupported)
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
    fn browse_items_need_an_id_and_a_title() {
        let item = BrowseItem {
            id: None,
            title: None,
            thumbnail: None,
        };
        assert!(item.to_manga().unwrap().is_none());
        let item = BrowseItem {
            id: Some("138".to_owned()),
            title: Some(" Moon Shark ".to_owned()),
            thumbnail: Some("webtoon/a.jpg".to_owned()),
        };
        let manga = item.to_manga().unwrap().unwrap();
        assert_eq!(manga.url, "/Webtoon/episode/138/1/");
        assert_eq!(manga.title.as_deref(), Some("Moon Shark"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://d2gfgyilxd7m0r.cloudfront.net/webtoon/a.jpg")
        );
    }

    #[test]
    fn chapters_come_from_the_onclick_and_keep_locked_episodes() {
        let html = Html::parse_fragment(
            r#"<div class="webtoon_list_type_06"><a href="javascript:;" onclick="javascript:webtoonpay('38318','','66')"><div class="title">Ep.66</div></a></div>
               <div class="webtoon_list_type_06"><a href="javascript:;" onclick="javascript:viewPage('4845')"><div class="title">Ep. 01</div></a></div>"#,
        );
        let chapters = chapters_of(&html, "138").unwrap();
        assert_eq!(
            chapters.first().unwrap().url,
            "/Webtoon/episodeview/138/38318/1/1/asc"
        );
        assert_eq!(chapters.first().unwrap().name, "🔒 Ep.66");
        assert_eq!(
            chapters.first().unwrap().memo.get("locked"),
            Some(&Value::Bool(true))
        );
        assert_eq!(
            chapters.get(1).unwrap().url,
            "/Webtoon/episodeview/138/4845/1/1/asc"
        );
        assert_eq!(chapters.get(1).unwrap().name, "Ep. 01");
        assert!(chapters.get(1).unwrap().memo.is_empty());
    }

    #[test]
    fn the_page_count_comes_from_the_go_page_script() {
        let html = Html::parse_fragment(
            "<script>function goPage(){ page=page+1; } var totalPage = 7;</script>",
        );
        assert_eq!(page_count(&html).unwrap(), 7);
    }

    #[test]
    fn the_day_filter_defaults_to_all() {
        let changes: Vec<FilterChange> = Vec::new();
        assert_eq!(weekday(&changes), ALL_DAYS);
    }
}
