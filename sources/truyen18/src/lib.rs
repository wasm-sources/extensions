#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod filters;
mod html;
mod nextjs;
mod query;
mod settings;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::filter_list;
use crate::html::{
    abs_attr, base_url, extract_image_url, first_ancestor, has_descendant, jsoup_text,
    parse_body_fragment, selector, without_domain,
};
use crate::settings::Settings;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const NAME: &str = "Truyen18";
const BASE_URL: &str = "https://truyen18.co";
const SOURCE_ID: i64 = 7_451_996_450_063_331_380;
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;

static CARD_LINKS: LazyLock<Option<Selector>> = LazyLock::new(|| Selector::parse("a[href]").ok());

pub struct Truyen18 {
    info: SourceInfo,
    net: Net,
    now: Clock,
    settings: Settings,
}

impl Truyen18 {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            settings: Settings::new(BASE_URL),
        }
    }

    async fn get_page(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = html::parse(&response.text());
        let base = base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    fn paged_url(&self, path: &str, page: i32) -> String {
        let base = self.settings.base_url();
        if page > 1 {
            format!("{base}{path}/page/{page}")
        } else {
            format!("{base}{path}")
        }
    }

    async fn parse_manga_page(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_page(url).await?;
        let links = selector("main a[href^=\"/doc-truyen\"]")?;
        let next = selector("link[rel=next]")?;
        let base_url_str = self.settings.base_url();
        let mut seen: Vec<String> = Vec::new();
        let mut mangas = Vec::new();
        for link in doc.select(&links) {
            if !has_descendant(link, "h3") {
                continue;
            }
            let manga = Self::parse_manga_element(&base, &base_url_str, link);
            if seen.contains(&manga.url) {
                continue;
            }
            seen.push(manga.url.clone());
            mangas.push(manga);
        }
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next).next().is_some(),
        })
    }

    fn parse_manga_element(base: &Url, base_url_str: &str, element: ElementRef<'_>) -> SManga {
        let path = element.attr("href").unwrap_or_default().to_owned();
        let card_links = CARD_LINKS.as_ref();
        let card = card_links.and_then(|links| {
            first_ancestor(element, |ancestor| {
                ancestor.select(links).any(|link| {
                    link.attr("href") == Some(path.as_str()) && has_descendant(link, "img[src]")
                })
            })
        });
        let heading = selector("h3").ok();
        let image = selector("img[src]").ok();
        let title = heading
            .as_ref()
            .and_then(|heading| element.select(heading).next())
            .map(jsoup_text);
        let thumbnail = card
            .zip(card_links)
            .and_then(|(card, links)| {
                card.select(links).find(|link| {
                    link.attr("href") == Some(path.as_str()) && has_descendant(*link, "img[src]")
                })
            })
            .and_then(|link| image.as_ref().and_then(|image| link.select(image).next()))
            .and_then(|img| extract_image_url(base, img));
        SManga {
            url: without_domain(base_url_str, &abs_attr(base, element, "href")),
            title,
            thumbnail_url: thumbnail,
            ..SManga::default()
        }
    }

    fn info_value(doc: &Html, label: &str) -> Option<String> {
        let spans = selector("main span").ok()?;
        let needle = format!("{label}:").to_lowercase();
        let row = doc
            .select(&spans)
            .find(|span| jsoup_text(*span).to_lowercase() == needle)?;
        let parent = row.parent()?;
        parent
            .children()
            .filter_map(ElementRef::wrap)
            .nth(1)
            .map(jsoup_text)
    }

    fn parse_details(doc: &Html, base: &Url, manga: &SManga) -> Result<SManga, SourceError> {
        let title_sel = selector("main h1")?;
        let title = doc
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("Missing title".to_owned()))?;
        let poster = selector("main img[alt][src]")?;
        let genre_links = selector("main a[href*='/category/'], main a[href*='/tag/']")?;
        let mut genres: Vec<String> = Vec::new();
        for link in doc.select(&genre_links) {
            let name = jsoup_text(link);
            if !genres.contains(&name) {
                genres.push(name);
            }
        }
        let paragraphs = selector("main p")?;
        let description = doc
            .select(&paragraphs)
            .map(jsoup_text)
            .find(|text| text.starts_with("Nội dung cập nhật"));
        let status = Self::info_value(doc, "Trạng thái");
        Ok(SManga {
            url: manga.url.clone(),
            title: Some(title),
            thumbnail_url: doc
                .select(&poster)
                .next()
                .and_then(|img| extract_image_url(base, img)),
            author: Self::info_value(doc, "Tác giả"),
            status: parse_status(status.as_deref()),
            original_language: genres
                .iter()
                .find_map(|v| ext_common::metadata::comic_type_language(v))
                .map(str::to_owned)
                .or_else(|| match Self::info_value(doc, "Quốc gia")?.as_str() {
                    "Nhật Bản" => Some("ja".into()),
                    "Hàn Quốc" => Some("ko".into()),
                    "Trung Quốc" => Some("zh".into()),
                    _ => None,
                }),
            content_rating: Some(ext_common::api::ContentRating::Adults),
            stats: ext_common::api::MangaStats {
                views: Self::info_value(doc, "Lượt xem")
                    .as_deref()
                    .and_then(parse_count),
                ..Default::default()
            },
            extra_info: [
                ("Quốc gia", Self::info_value(doc, "Quốc gia")),
                (
                    "Doujinshi",
                    Self::info_value(doc, "Doujinshi").filter(|v| v != "Đang cập nhật"),
                ),
            ]
            .into_iter()
            .filter_map(|(label, value)| {
                Some(ext_common::api::ExtraInfo {
                    label: label.into(),
                    value: value.filter(|v| !v.trim().is_empty())?,
                })
            })
            .collect(),
            genre: if genres.is_empty() {
                None
            } else {
                Some(genres.join(", "))
            },
            description,
            genres,
            initialized: true,
            ..SManga::default()
        })
    }

    fn parse_chapters(
        &self,
        doc: &Html,
        base: &Url,
        base_url_str: &str,
    ) -> Result<Vec<SChapter>, SourceError> {
        let headings = selector("main h2")?;
        let Some(section) = doc
            .select(&headings)
            .find(|heading| jsoup_text(*heading).contains("Danh sách chương"))
            .and_then(|heading| {
                heading
                    .ancestors()
                    .filter_map(ElementRef::wrap)
                    .find(|ancestor| ancestor.value().name() == "section")
            })
        else {
            return Ok(Vec::new());
        };
        let links = selector("a[href*=\"/chapter-\"]")?;
        let mut seen: Vec<String> = Vec::new();
        let mut chapters = Vec::new();
        for link in section.select(&links) {
            let absolute = abs_attr(base, link, "href");
            if seen.contains(&absolute) {
                continue;
            }
            seen.push(absolute.clone());
            let row = first_ancestor(link, |ancestor| jsoup_text(ancestor).contains("Đăng lúc:"));
            let spans = selector("span")?;
            let views = row
                .and_then(|r| r.parent())
                .and_then(ElementRef::wrap)
                .and_then(|p| p.select(&spans).map(jsoup_text).find(|s| s.contains('👁')))
                .as_deref()
                .and_then(parse_count);
            let date_text = row.map(jsoup_text).and_then(|text| {
                text.split("Đăng lúc:")
                    .nth(1)
                    .map(|part| part.trim().to_owned())
            });
            let title = link.attr("title").unwrap_or_default();
            let name = title
                .rsplit(" - ")
                .next()
                .unwrap_or_default()
                .trim()
                .to_owned();
            let name = if name.is_empty() {
                jsoup_text(link)
            } else {
                name
            };
            chapters.push(SChapter {
                stats: ext_common::api::ChapterStats { views, likes: None },
                url: without_domain(base_url_str, &absolute),
                name,
                date_upload: date_text
                    .map_or(0, |text| date::parse_chapter_date(&text, (self.now)())),
                ..SChapter::default()
            });
        }
        Ok(chapters)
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

fn parse_status(text: Option<&str>) -> i32 {
    let Some(status) = text.map(str::to_lowercase) else {
        return 0;
    };
    if status.contains("đang tiến hành") || status.contains("đang cập nhật") {
        ONGOING
    } else if status.contains("hoàn thành") {
        COMPLETED
    } else {
        0
    }
}

#[async_trait]
impl Source for Truyen18 {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.settings.preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.settings.set(position, value);
        Ok(self.settings.preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.parse_manga_page(self.paged_url("/xem-nhieu-nhat", page))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.parse_manga_page(self.paged_url("/moi-cap-nhat", page))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            return self.popular(page).await;
        }
        let base = self.settings.base_url();
        let path = if page > 1 {
            format!("/search/page/{page}")
        } else {
            "/search".to_owned()
        };
        let url = format!("{base}{path}?q={}", query::query_encode(query));
        self.parse_manga_page(url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{}{}", self.settings.base_url(), manga.url);
        let (doc, base) = self.get_page(url).await?;
        let details = Self::parse_details(&doc, &base, &manga)?;
        let chapters = self.parse_chapters(&doc, &base, &self.settings.base_url())?;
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
        let base = self.settings.base_url();
        let manga_url = manga.map(|manga| format!("{base}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let base = self.settings.base_url();
        let chapter_url = format!("{base}{}", chapter.url);
        let Ok(parsed) = Url::parse(&chapter_url) else {
            return Ok(Vec::new());
        };
        let Some(chapter_slug) = parsed
            .path_segments()
            .and_then(|mut segments| segments.next_back())
            .map(str::to_owned)
        else {
            return Ok(Vec::new());
        };
        let response = self.net.send(Request::get(chapter_url)).await?.success()?;
        let body = response.text();
        let reader = nextjs::extract_matching(&body, &|value| {
            value.get("slug").and_then(Value::as_str) == Some(chapter_slug.as_str())
                && value
                    .get("content")
                    .and_then(Value::as_str)
                    .is_some_and(|content| !content.trim().is_empty())
        });
        let Some(reader) = reader else {
            return Ok(Vec::new());
        };
        let Some(content) = reader.get("content").and_then(Value::as_str) else {
            return Ok(Vec::new());
        };
        let Ok(page_base) = Url::parse(&base) else {
            return Ok(Vec::new());
        };
        let fragment = parse_body_fragment(content);
        let images = selector("img[src]")?;
        Ok(fragment
            .select(&images)
            .map(|img| abs_attr(&page_base, img, "src"))
            .filter(|url| !url.ends_with("/bn.png"))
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
            .ok_or_else(|| SourceError::Other("page has no image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn parse_count(raw: &str) -> Option<i64> {
    let value = raw.trim().trim_start_matches(|c: char| !c.is_ascii_digit());
    let (digits, suffix) = value.split_at(
        value
            .find(|c: char| !c.is_ascii_digit() && !matches!(c, ',' | '.'))
            .unwrap_or(value.len()),
    );
    let scale = match suffix
        .trim()
        .chars()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
    {
        'k' => 1000,
        'm' => 1_000_000,
        'b' => 1_000_000_000,
        _ => return digits.replace([',', '.'], "").parse().ok(),
    };
    let value = digits.replace(',', ".").parse::<f64>().ok()? * f64::from(scale);
    format!("{value:.0}").parse().ok()
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_status_labels() {
        assert_eq!(parse_status(Some("Đang tiến hành")), 1);
        assert_eq!(parse_status(Some("Đang cập nhật")), 1);
        assert_eq!(parse_status(Some("Hoàn thành")), 2);
        assert_eq!(parse_status(Some("khác")), 0);
        assert_eq!(parse_status(None), 0);
    }
}
