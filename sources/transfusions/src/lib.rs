#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDateTime, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://transfusionscomic.com";
const SOURCE_ID: i64 = 5_319_904_942_713_339_679;
const NAME: &str = "Transfusions";
const ARCHIVE_PATH: &str = "/comic/archive";
const AUTHOR: &str = "Anni K.";
const DESCRIPTION: &str = concat!(
    "Transfusions is a love story between Dylan, a media student, and a young, ",
    "arrogant vampire called Joa. Their relationship develops from threats and bickering into a gentle but ",
    "passionate romance. The story has two parts. The first part, Book 1, focuses on Joa and Dylan's ",
    "relationship. Book 2 has more vampire action."
);
const NEXT_STORYLINE: &str = "next_storyline";
const MAX_PAGES: usize = 500;
const ZONE_OFFSET_SECS: i32 = 7 * 3600;
const DATE_FORMAT: &str = "%B %d, %Y at %H:%M";

pub struct Transfusions {
    info: SourceInfo,
    net: Net,
}

impl Transfusions {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn create_manga() -> SManga {
        SManga {
            url: ARCHIVE_PATH.to_owned(),
            title: Some(NAME.to_owned()),
            author: Some(AUTHOR.to_owned()),
            artist: Some(AUTHOR.to_owned()),
            status: 2,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            description: Some(DESCRIPTION.to_owned()),
            thumbnail_url: Some(format!("{BASE_URL}/uploads/1537402414-2_joa.png")),
            ..SManga::default()
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
    }

    async fn fetch_archive(&self) -> Result<Vec<Storyline>, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{ARCHIVE_PATH}")).await?;
        let sel = selector(".cc-storyline-contain")?;
        let header_sel = selector(".cc-storyline-header a")?;
        let mut parents: Vec<(i32, String)> = Vec::new();
        let mut storylines = Vec::new();
        for element in doc.select(&sel) {
            let indent = elem_indent(element);
            let link = element
                .select(&header_sel)
                .next()
                .ok_or_else(|| SourceError::Other("missing storyline link".to_owned()))?;
            let title = jsoup_text(link);
            parents.retain(|(parent_indent, _)| *parent_indent < indent);
            let mut parts: Vec<String> = parents.iter().map(|(_, name)| name.clone()).collect();
            parts.push(title.clone());
            parents.push((indent, title));
            storylines.push(Storyline {
                name: parts.join(" - "),
                url: abs_url(&base, link, "href"),
            });
        }
        Ok(storylines)
    }

    async fn first_page_date(&self, url: &str) -> Result<i64, SourceError> {
        let (doc, _) = self.get_doc(url).await?;
        let sel = selector(".cc-publishtime")?;
        let posted = doc.select(&sel).next().map(jsoup_text);
        Ok(parse_posted_date(posted.as_deref()))
    }

    async fn fetch_chapter_list(&self) -> Result<Vec<SChapter>, SourceError> {
        let mut dated = Vec::new();
        for storyline in self.fetch_archive().await? {
            let date = self.first_page_date(&storyline.url).await?;
            dated.push((storyline, date));
        }
        dated.sort_by_key(|(_, date)| *date);
        let mut chapters: Vec<SChapter> = dated
            .iter()
            .enumerate()
            .map(|(index, (storyline, date))| {
                let next = dated
                    .get(index + 1)
                    .map_or("", |(next, _)| next.url.as_str());
                let mut memo = serde_json::Map::new();
                memo.insert(NEXT_STORYLINE.to_owned(), serde_json::Value::from(next));
                SChapter {
                    url: strip_domain(&storyline.url),
                    name: storyline.name.clone(),
                    chapter_number: chapter_number(index),
                    date_upload: *date,
                    memo,
                    ..SChapter::default()
                }
            })
            .collect();
        chapters.reverse();
        Ok(chapters)
    }

    async fn archive_ends(&self) -> Result<Vec<String>, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{ARCHIVE_PATH}")).await?;
        let sel = selector(".cc-storyline-header a")?;
        Ok(doc
            .select(&sel)
            .map(|link| abs_url(&base, link, "href"))
            .collect())
    }
}

struct Storyline {
    name: String,
    url: String,
}

fn elem_indent(element: ElementRef<'_>) -> i32 {
    let style = element.attr("style").unwrap_or_default();
    let rest = style
        .split_once("margin-left:")
        .map_or("", |(_, rest)| rest);
    let value = rest.split_once("px").map_or(rest, |(value, _)| value);
    value.trim().parse::<i32>().unwrap_or(0)
}

fn chapter_number(index: usize) -> f32 {
    u16::try_from(index.saturating_add(1)).map_or_else(|_| f32::from(u16::MAX), f32::from)
}

fn parse_posted_date(text: Option<&str>) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    let raw = text.strip_prefix("Posted ").unwrap_or(text).trim();
    let Ok(naive) = NaiveDateTime::parse_from_str(raw, DATE_FORMAT) else {
        return 0;
    };
    let Some(zone) = FixedOffset::east_opt(ZONE_OFFSET_SECS) else {
        return 0;
    };
    zone.from_local_datetime(&naive)
        .single()
        .map_or(0, |dt| dt.timestamp_millis())
}

fn next_storyline(chapter: &SChapter) -> Option<String> {
    chapter
        .memo
        .get(NEXT_STORYLINE)
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
}

#[async_trait]
impl Source for Transfusions {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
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
            mangas: vec![Self::create_manga()],
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let needle = query.trim().to_lowercase();
        let manga = Self::create_manga();
        let matches = manga
            .title
            .as_deref()
            .is_some_and(|title| title.to_lowercase().contains(&needle));
        Ok(MangasPage {
            mangas: if matches { vec![manga] } else { Vec::new() },
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = if fetch_details {
            Self::create_manga()
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            self.fetch_chapter_list().await?
        } else {
            chapters
        };
        manga = details;
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters,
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
        let ends = match next_storyline(chapter) {
            Some(next) => vec![next],
            None => self.archive_ends().await?,
        };
        let images_sel = selector("#cc-comic")?;
        let next_sel = selector("a.cc-next")?;
        let mut images: Vec<String> = Vec::new();
        let mut url = Some(format!("{BASE_URL}{}", chapter.url));
        let mut count = 0;
        while let Some(current) = url.take() {
            if count >= MAX_PAGES {
                break;
            }
            count += 1;
            let (doc, base) = self.get_doc(&current).await?;
            images.extend(
                doc.select(&images_sel)
                    .map(|img| abs_url(&base, img, "src")),
            );
            url = doc
                .select(&next_sel)
                .next()
                .map(|link| abs_url(&base, link, "href"))
                .filter(|next| !ends.contains(next));
        }
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posted_date_is_read_in_the_recording_zone() {
        assert_eq!(
            parse_posted_date(Some("Posted March 14, 2021 at 09:05")),
            1_615_687_500_000
        );
        assert_eq!(
            parse_posted_date(Some("Posted January 2, 2019 at 00:00")),
            1_546_362_000_000
        );
        assert_eq!(parse_posted_date(Some("Posted not a date")), 0);
        assert_eq!(parse_posted_date(None), 0);
    }

    #[test]
    fn indent_comes_from_the_inline_style() {
        let html = Html::parse_fragment(r#"<div class="x" style="margin-left:50px"></div>"#);
        let element = html.root_element().first_child().and_then(ElementRef::wrap);
        assert_eq!(element.map(elem_indent), Some(50));
        let html = Html::parse_fragment(r#"<div class="x"></div>"#);
        let element = html.root_element().first_child().and_then(ElementRef::wrap);
        assert_eq!(element.map(elem_indent), Some(0));
    }

    #[test]
    fn strip_domain_keeps_the_path() {
        assert_eq!(
            strip_domain("https://transfusionscomic.com/comic/example-page"),
            "/comic/example-page"
        );
        assert_eq!(strip_domain("not a url"), "not a url");
    }
}
