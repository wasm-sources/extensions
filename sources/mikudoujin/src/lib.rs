mod html;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;
use url::form_urlencoded;

use crate::html::{
    abs_url, doc_base_url, doc_title, jsoup_text, own_text, parse_selector, strip_domain,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const DEFAULT_BASE_URL: &str = "https://miku-doujin.com";
const SOURCE_ID: i64 = 3_142_948_916_822_290_453;
const COMPLETED: i32 = 2;
const PREF_BASE_URL: &str = "overrideBaseUrl";
const PAGING_BUTTON: &str = "button.btn-secondary";

const GENRES: &[(&str, &str)] = &[
    ("ทั้งหมด", ""),
    ("โดจิน แปลไทย", "category/โดจิน แปลไทย"),
    ("Ahegao", "genre/Ahegao"),
    ("NTR", "genre/NTR"),
    ("SM", "genre/SM"),
    ("Uncensored", "genre/Uncensored"),
    ("Yaoi", "genre/Yaoi"),
    ("Yuri", "genre/Yuri"),
    ("ครอบครัว", "genre/ครอบครัว"),
    ("คอมดี้", "genre/คอมดี้"),
    ("ซิสเตอร์", "genre/ซิสเตอร์"),
    ("ดราม่า", "genre/ดราม่า"),
    ("ตำรวจ", "genre/ตำรวจ"),
    ("นมปานกลาง", "genre/นมปานกลาง"),
    ("นมเล็ก", "genre/นมเล็ก"),
    ("นมใหญ่", "genre/นมใหญ่"),
    ("นักเรียน", "genre/นักเรียน"),
    ("บังคับ", "genre/บังคับ"),
    ("ปีศาจ นางฟ้า แวมไพร์", "genre/ปีศาจ นางฟ้า แวมไพร์"),
    ("ผี-ซอมบี้", "genre/ผี-ซอมบี้"),
    ("พยาบาล", "genre/พยาบาล"),
    ("พี่สาว น้องสาว", "genre/พี่สาว น้องสาว"),
    ("ฟุตะนาริ", "genre/ฟุตะนาริ"),
    ("ภาพสี", "genre/ภาพสี"),
    ("มิโกะ", "genre/มิโกะ"),
    ("ลักหลับ", "genre/ลักหลับ"),
    ("สลับร่าง ชาย หญิง", "genre/สลับร่าง ชาย หญิง"),
    ("สะกดจิต", "genre/สะกดจิต"),
    ("สาวกีฬา", "genre/สาวกีฬา"),
    ("สาวดุ้น", "genre/สาวดุ้น"),
    ("สาวผิวแทน", "genre/สาวผิวแทน"),
    ("สาวมอนสเตอร์", "genre/สาวมอนสเตอร์"),
    ("สาวหูสัตว์", "genre/สาวหูสัตว์"),
    ("สาวออฟฟิศ", "genre/สาวออฟฟิศ"),
    ("สาวเกล", "genre/สาวเกล"),
    ("สาวแว่น", "genre/สาวแว่น"),
    ("สาวใหญ่/แม่บ้าน", "genre/สาวใหญ่/แม่บ้าน"),
    ("หนวด-สัตว์", "genre/หนวด-สัตว์"),
    ("หยุดเวลา", "genre/หยุดเวลา"),
    ("อาจารย์", "genre/อาจารย์"),
    ("ฮาร์ดคอร์", "genre/ฮาร์ดคอร์"),
    ("ฮาเร็ม", "genre/ฮาเร็ม"),
    ("เมด สาวใช้ สาวคาเฟ่", "genre/เมด สาวใช้ สาวคาเฟ่"),
    ("เอลฟ์", "genre/เอลฟ์"),
    ("แฟนตาซี", "genre/แฟนตาซี"),
    ("โซ", "genre/โซ"),
    ("โดนรุม", "genre/โดนรุม"),
    ("โรแมนติก", "genre/โรแมนติก"),
    ("โล", "genre/โล"),
    ("ไอดอล", "genre/ไอดอล"),
];

pub struct MikuDoujin {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    base_url: Mutex<String>,
}

fn missing(message: &str) -> SourceError {
    SourceError::Other(message.to_owned())
}

fn build_filters() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "Text search ignores filters".to_owned(),
        },
        Filter::Select {
            name: "ประเภท".to_owned(),
            values: GENRES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
    ]
}

fn genre_part(changes: &[FilterChange]) -> String {
    changes
        .iter()
        .rev()
        .find(|change| change.position == 1)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .and_then(|index| GENRES.get(index))
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

fn manga_list_parse(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let items = parse_selector("div.col-6.inz-col")?;
    let mut mangas = Vec::new();
    for element in doc.select(&items) {
        let Some(link) = element.select(&parse_selector("a")?).next() else {
            continue;
        };
        let title = link
            .select(&parse_selector("div.inz-title")?)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| missing("Missing title"))?;
        let thumbnail_url = link
            .select(&parse_selector("img")?)
            .next()
            .map(|image| abs_url(base, image, "src"));
        mangas.push(SManga {
            url: strip_domain(link.attr("href").unwrap_or_default()),
            title: Some(title),
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        });
    }
    let has_next_page = !mangas.is_empty() && older_button_enabled(doc)?;
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn older_button_enabled(doc: &Html) -> Result<bool, SourceError> {
    Ok(doc
        .select(&parse_selector(PAGING_BUTTON)?)
        .find(|button| jsoup_text(*button).to_lowercase().contains("older"))
        .is_some_and(|button| button.attr("disabled").is_none()))
}

fn manga_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let info = doc
        .select(&parse_selector("div.sr-card-body")?)
        .next()
        .ok_or_else(|| missing("Details not found"))?;
    let title = doc_title(doc);
    if title.is_empty() {
        return Err(missing("Missing title"));
    }
    let author = info
        .select(&parse_selector("div.col-md-8 p a.badge-secondary")?)
        .nth(2)
        .map(own_text);
    let genre = info
        .select(&parse_selector("div.col-md-8 div.tags a")?)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    let description = info
        .select(&parse_selector("div.col-md-8")?)
        .next()
        .map(own_text);
    let thumbnail_url = info
        .select(&parse_selector("div.col-md-4 img")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    let episodes: Vec<_> = doc
        .select(&parse_selector("table.table-episode tr td a")?)
        .collect();
    let has_end = episodes
        .iter()
        .any(|link| jsoup_text(*link).split(' ').next_back() == Some("จบ"));
    let status = if episodes.is_empty() || has_end {
        COMPLETED
    } else {
        0
    };
    Ok(SManga {
        title: Some(title),
        author: author.clone(),
        artist: author,
        genre: Some(genre),
        description,
        thumbnail_url,
        status,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        ..SManga::default()
    })
}

fn chapter_list(doc: &Html, manga_url: &str) -> Result<Vec<SChapter>, SourceError> {
    let rows = parse_selector("table.table-episode tr")?;
    let elements: Vec<_> = doc.select(&rows).collect();
    if elements.is_empty() {
        return Ok(vec![SChapter {
            url: manga_url.to_owned(),
            name: "Chapter 1".to_owned(),
            chapter_number: 1.0,
            ..SChapter::default()
        }]);
    }
    let mut chapters = Vec::new();
    for (index, element) in elements.into_iter().enumerate() {
        let Some(link) = element.select(&parse_selector("td a")?).next() else {
            continue;
        };
        let name = jsoup_text(link);
        let number = if name.is_empty() {
            0.0
        } else {
            name.split(' ')
                .next_back()
                .and_then(|word| word.parse::<f32>().ok())
                .unwrap_or_else(|| f32_from_index(index))
        };
        chapters.push(SChapter {
            url: strip_domain(link.attr("href").unwrap_or_default()),
            name,
            chapter_number: number,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn f32_from_index(index: usize) -> f32 {
    u16::try_from(index).map_or(0.0, f32::from) + 1.0
}

impl MikuDoujin {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MikuDoujin".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("MikuDoujin ({})", lang.to_uppercase()),
                base_url: Some(DEFAULT_BASE_URL.to_owned()),
                home_url: Some(DEFAULT_BASE_URL.to_owned()),
            },
            net,
            _now: now,
            base_url: Mutex::new(DEFAULT_BASE_URL.to_owned()),
        }
    }

    fn base_url(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| DEFAULT_BASE_URL.to_owned(), |guard| guard.clone())
    }

    fn request_url(&self, path: &str) -> Result<String, SourceError> {
        Url::parse(&format!("{}{path}", self.base_url()))
            .map(|url| url.to_string())
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.base_url(), chapter.url)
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

    async fn search_document(&self, query: &str) -> Result<(Html, Url), SourceError> {
        let body: String = form_urlencoded::Serializer::new(String::new())
            .append_pair("keysearch", query.trim())
            .finish();
        let request = Request::post(
            self.request_url("/controller/search/general/")?,
            body.into_bytes(),
        )
        .header("Content-Type", "application/x-www-form-urlencoded");
        let response = self.net.send(request).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn popular_page(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .get_doc(&self.request_url(&format!("/?page={page}"))?)
            .await?;
        manga_list_parse(&doc, &base)
    }
}

#[async_trait]
impl Source for MikuDoujin {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let current = self.base_url();
        Ok(vec![Preference::EditTextPreference {
            key: Some(PREF_BASE_URL.to_owned()),
            title: Some("Custom Base URL".to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(DEFAULT_BASE_URL.to_owned()),
            dialog_title: Some("Custom Base URL".to_owned()),
            dialog_message: Some("Leave blank to use the default URL.".to_owned()),
            text: None,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(text) = value
            && let Ok(mut guard) = self.base_url.lock()
        {
            *guard = sanitized_base_url(&text);
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.popular_page(page).await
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
            let (doc, base) = self.search_document(query).await?;
            return manga_list_parse(&doc, &base);
        }
        let genre = genre_part(filters);
        if genre.is_empty() {
            return self.popular_page(page).await;
        }
        let (doc, base) = self
            .get_doc(&self.request_url(&format!("/{genre}/?page={page}"))?)
            .await?;
        manga_list_parse(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&self.manga_url(&manga)).await?;
        let mut details = manga_details(&doc, &base)?;
        details.url.clone_from(&manga.url);
        let chapters = chapter_list(&doc, &manga.url)?;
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
            manga.map(|manga| self.manga_url(manga)),
            chapters
                .iter()
                .map(|chapter| Some(self.chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&self.chapter_url(chapter)).await?;
        let selector =
            parse_selector("div#v-pills-tabContent img.lazy, div#v-pills-tabContent img.page-img")?;
        Ok(doc
            .select(&selector)
            .enumerate()
            .map(|(index, element)| {
                let lazy = abs_url(&base, element, "data-src");
                let image_url = if lazy.is_empty() {
                    abs_url(&base, element, "src")
                } else {
                    lazy
                };
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                }
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| missing("missing image url"))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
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

fn sanitized_base_url(text: &str) -> String {
    if text.trim().is_empty() {
        return DEFAULT_BASE_URL.to_owned();
    }
    let Ok(url) = Url::parse(text.trim()) else {
        return DEFAULT_BASE_URL.to_owned();
    };
    let Some(host) = url.host_str() else {
        return DEFAULT_BASE_URL.to_owned();
    };
    let port = url.port_or_known_default().unwrap_or(0);
    let default_port = if url.scheme() == "https" { 443 } else { 80 };
    if port == default_port {
        format!("{}://{host}", url.scheme())
    } else {
        format!("{}://{host}:{port}", url.scheme())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn genre_urls_percent_encode_non_ascii_paths() {
        let source = MikuDoujin::new("th", Net::Tape("unused".into()), Arc::new(|| 0));
        let url = source.request_url("/genre/สลับร่าง ชาย หญิง/?page=1").unwrap();
        assert_eq!(
            url,
            "https://miku-doujin.com/genre/%E0%B8%AA%E0%B8%A5%E0%B8%B1%E0%B8%9A%E0%B8%A3%E0%B9%88%E0%B8%B2%E0%B8%87%20%E0%B8%8A%E0%B8%B2%E0%B8%A2%20%E0%B8%AB%E0%B8%8D%E0%B8%B4%E0%B8%87/?page=1"
        );
        assert_eq!(
            source.request_url("/?page=2").unwrap(),
            "https://miku-doujin.com/?page=2"
        );
    }

    #[test]
    fn base_url_preference_is_sanitized() {
        assert_eq!(
            sanitized_base_url("https://example.com/path?q=1"),
            "https://example.com"
        );
        assert_eq!(sanitized_base_url("   "), DEFAULT_BASE_URL);
        assert_eq!(
            sanitized_base_url("http://example.com:8080/x"),
            "http://example.com:8080"
        );
    }

    #[test]
    fn chapter_numbers_come_from_the_name_tail() {
        assert_eq!(f32_from_index(0), 1.0);
        assert_eq!(f32_from_index(2), 3.0);
    }
}
