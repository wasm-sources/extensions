mod html;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::{Net, Request};
use scraper::{Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector, strip_domain};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const HOSTS: &[&str; 3] = &["hxy4.com", "qimeitj.com", "hxy10.com"];
const PREF_MIRROR: &str = "preferred_mirror";
const CATEGORIES: &[&str] = &[
    "恐怖", "科幻", "悬疑", "真人", "穿越", "战争", "后宫", "霸总", "搞笑", "生活", "恋爱", "校园",
    "修真", "玄幻", "热血",
];
const AREAS: &[(&str, Option<&str>)] = &[
    ("全部", None),
    ("韩漫", Some("3")),
    ("日漫", Some("2")),
    ("国漫", Some("1")),
];
const STATUSES: &[(&str, Option<&str>)] =
    &[("全部", None), ("连载", Some("2")), ("完结", Some("1"))];

pub struct BudingManhua {
    info: SourceInfo,
    net: Net,
    mirror: Mutex<usize>,
}

impl BudingManhua {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 9_008_068_601_279_275_187,
                name: "布丁漫画".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("布丁漫画 ({})", lang.to_uppercase()),
                base_url: Some(format!("https://{}", HOSTS[0])),
                home_url: Some(format!("https://{}", HOSTS[0])),
            },
            net,
            mirror: Mutex::new(0),
        }
    }

    fn base_url(&self) -> String {
        let index = self
            .mirror
            .lock()
            .map_or(0, |guard| (*guard).min(HOSTS.len() - 1));
        format!("https://{}", (*HOSTS.get(index).unwrap_or(&HOSTS[0])))
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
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

    async fn get_book_list(
        &self,
        page: i32,
        category: Option<&str>,
        area: Option<&str>,
        status: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{}/booklist", self.base_url()))
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        {
            let mut query = url.query_pairs_mut();
            if let Some(category) = category {
                query.append_pair("cate", category);
            }
            if let Some(area) = area {
                query.append_pair("area", area);
            }
            if let Some(status) = status {
                query.append_pair("end", status);
            }
            query.append_pair("page", &page.to_string());
        }
        let (doc, base) = self.get_doc(url.as_str()).await?;
        let items = parse_selector("ul.manga-list-2 li")?;
        let title_selector = parse_selector("p.manga-list-2-title a")?;
        let image_selector = parse_selector("img.manga-list-2-cover-img")?;
        let mut mangas = Vec::new();
        for item in doc.select(&items) {
            let Some(link) = item.select(&title_selector).next() else {
                continue;
            };
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, link, "href")),
                title: Some(jsoup_text(link)),
                thumbnail_url: item
                    .select(&image_selector)
                    .next()
                    .map(|image| abs_url(&base, image, "src")),
                ..SManga::default()
            });
        }
        let next = parse_selector("ul.pagination li:last-child a[href*='page=']")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next).next().is_some(),
        })
    }

    async fn search_page(&self, query: &str) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{}/search", self.base_url()))
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        url.query_pairs_mut().append_pair("keyword", query.trim());
        let (doc, base) = self.get_doc(url.as_str()).await?;
        let links = parse_selector("div.book-list-cover a")?;
        let image_selector = parse_selector("img")?;
        let mangas = doc
            .select(&links)
            .map(|link| SManga {
                url: strip_domain(&abs_url(&base, link, "href")),
                title: link.attr("title").map(str::to_owned),
                thumbnail_url: link
                    .select(&image_selector)
                    .next()
                    .map(|image| abs_url(&base, image, "data-original")),
                ..SManga::default()
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    fn parse_details(manga: &SManga, doc: &Html, base: &Url) -> Result<SManga, SourceError> {
        let title = doc
            .select(&parse_selector("p.detail-main-info-title")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let anchor = parse_selector("a")?;
        let area = doc
            .select(&parse_selector("p.detail-main-info-author")?)
            .find(|line| jsoup_text(*line).contains("地区"))
            .and_then(|line| line.select(&anchor).next())
            .map(jsoup_text);
        let original_language = match area.as_deref() {
            Some("日本" | "日漫") => Some("ja"),
            Some("韩国" | "韩漫") => Some("ko"),
            Some("国漫" | "国产" | "大陆" | "内地" | "中国" | "港台") => Some("zh"),
            _ => None,
        }
        .map(str::to_owned);
        let mut genres: Vec<String> = area.into_iter().collect();
        genres.extend(
            doc.select(&parse_selector("p.detail-main-info-class a")?)
                .map(jsoup_text)
                .filter(|genre| !genre.is_empty()),
        );
        let mut description = MarkdownDescription::default();
        if let Some(element) = doc.select(&parse_selector("p.detail-desc")?).next() {
            description.description_text(&jsoup_text(element));
        }
        Ok(SManga {
            url: manga.url.clone(),
            title: Some(jsoup_text(title)),
            thumbnail_url: doc
                .select(&parse_selector("div.detail-main-cover img")?)
                .next()
                .map(|image| abs_url(base, image, "data-original")),
            genre: Some(genres.join(", ")),
            original_language,
            genres,
            description: description.build(),
            ..SManga::default()
        })
    }

    fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
        let updated = doc
            .select(&parse_selector("span.detail-list-title-3")?)
            .next()
            .map_or(0, |element| {
                parse_date(jsoup_text(element).trim_end_matches("更新"))
            });
        let links = parse_selector("#detail-list-select a.chapteritem")?;
        let mut chapters: Vec<SChapter> = doc
            .select(&links)
            .map(|link| SChapter {
                url: strip_domain(&abs_url(base, link, "href")),
                name: jsoup_text(link),
                ..SChapter::default()
            })
            .collect();
        chapters.reverse();
        if let Some(first) = chapters.first_mut() {
            first.date_upload = updated;
        }
        Ok(chapters)
    }

    fn project_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.base_url(), manga.url)
    }

    async fn chapter_pages(&self, chapter: &SChapter) -> Result<Vec<String>, SourceError> {
        let next_selector = Selector::parse("a.view-bottom-bar-item[title=下一页][href]")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let image_selector = parse_selector("div.readForm img")?;
        let mut images = Vec::new();
        let mut url = Some(format!("{}{}", self.base_url(), chapter.url));
        while let Some(current) = url {
            let (doc, base) = self.get_doc(&current).await?;
            images.extend(
                doc.select(&image_selector)
                    .map(|image| abs_url(&base, image, "data-original")),
            );
            url = doc
                .select(&next_selector)
                .next()
                .map(|link| abs_url(&base, link, "href"));
        }
        Ok(images)
    }
}

fn parse_date(text: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d") else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(8 * 3600) else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|time| offset.from_local_datetime(&time).single())
        .map_or(0, |value| value.timestamp_millis())
}

#[async_trait]
impl Source for BudingManhua {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut values = vec!["全部".to_owned()];
        values.extend(CATEGORIES.iter().map(|category| (*category).to_owned()));
        Ok(vec![
            Filter::Header {
                name: "关键词搜索时不使用筛选".to_owned(),
            },
            Filter::Select {
                name: "题材".to_owned(),
                values,
                default: 0,
            },
            Filter::Select {
                name: "地区".to_owned(),
                values: AREAS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "进度".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let current = self.mirror.lock().map_or(0, |guard| *guard);
        Ok(vec![Preference::ListPreference {
            key: Some(PREF_MIRROR.to_owned()),
            title: Some("镜像站点".to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(current.to_string()),
            default: Some("0".to_owned()),
            entries: HOSTS.iter().map(|host| (*host).to_owned()).collect(),
            entry_values: (0..HOSTS.len()).map(|index| index.to_string()).collect(),
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(raw) = value
            && let Ok(mut guard) = self.mirror.lock()
        {
            let parsed = raw.parse::<usize>().unwrap_or(0);
            *guard = parsed.min(HOSTS.len() - 1);
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_book_list(page, None, None, None).await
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
        if !query.trim().is_empty() {
            return self.search_page(query).await;
        }
        let state = |position: i32| {
            filters
                .iter()
                .find(|change| change.position == position)
                .and_then(|change| change.select_state)
                .and_then(|value| usize::try_from(value).ok())
                .unwrap_or(0)
        };
        let category = CATEGORIES.get(state(1).wrapping_sub(1)).copied();
        let area = AREAS.get(state(2)).and_then(|(_, value)| *value);
        let status = STATUSES.get(state(3)).and_then(|(_, value)| *value);
        self.get_book_list(page, category, area, status).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&self.project_url(&manga)).await?;
        let mut details = Self::parse_details(&manga, &doc, &base)?;
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: Self::parse_chapters(&doc, &base)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.base_url();
        Ok((
            manga.map(|manga| format!("{base}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{base}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let images = self.chapter_pages(chapter).await?;
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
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
    fn mirrors_stay_inside_the_known_hosts() {
        let source = BudingManhua::new("zh", Net::Tape(std::path::PathBuf::new()), Arc::new(|| 0));
        assert_eq!(source.base_url(), "https://hxy4.com");
    }

    #[test]
    fn dates_are_the_start_of_the_day_in_shanghai() {
        assert_eq!(parse_date("2026-12-06"), 1_796_486_400_000);
        assert_eq!(parse_date(""), 0);
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
