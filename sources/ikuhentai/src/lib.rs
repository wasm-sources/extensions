#[cfg(target_arch = "wasm32")]
mod wasm;

mod filters;
mod html;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::{SORT_LABELS, filter_list, search_state};
use crate::html::{
    abs_url, abs_url_without_domain, doc_base_url, jsoup_text, lazy_url, parse_selector,
    strip_domain,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://ikuhentai.net";
const SOURCE_ID: i64 = 7_567_013_997_438_852_760;
const SPANISH_MONTHS: &[&str] = &[
    "enero",
    "febrero",
    "marzo",
    "abril",
    "mayo",
    "junio",
    "julio",
    "agosto",
    "septiembre",
    "octubre",
    "noviembre",
    "diciembre",
];

pub struct Ikuhentai {
    info: SourceInfo,
    net: Net,
}

impl Ikuhentai {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Ikuhentai".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Ikuhentai ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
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

    async fn parse_manga_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let card_selector =
            parse_selector("div.page-listing-item .page-item-detail, div.c-tabs-item__content")?;
        let image_selector = parse_selector("img")?;
        let link_selector = parse_selector("div.item-thumb > a, div.tab-thumb > a")?;
        let next_selector = parse_selector("a.nextpostslink, div.nav-previous > a")?;

        let mut mangas = Vec::new();
        for card in doc.select(&card_selector) {
            let thumbnail_url = card
                .select(&image_selector)
                .next()
                .map(|image| lazy_url(&base, image));
            let mut manga = SManga {
                thumbnail_url,
                ..SManga::default()
            };
            if let Some(link) = card.select(&link_selector).next() {
                manga.url = abs_url_without_domain(&base, link, "href");
                let title = link.attr("title").unwrap_or_default();
                manga.title = Some(if title.is_empty() {
                    jsoup_text(link)
                } else {
                    title.to_owned()
                });
            }
            mangas.push(manga);
        }
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_selector).next().is_some(),
        })
    }

    async fn fetch_details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let (doc, base) = self.get_doc(&Self::manga_url(manga)).await?;
        let info_selector = parse_selector("div.site-content")?;
        let info = doc
            .select(&info_selector)
            .next()
            .unwrap_or_else(|| doc.root_element());
        let author_selector = parse_selector("div.author-content")?;
        let artist_selector = parse_selector("div.artist-content")?;
        let genre_selector = parse_selector("div.genres-content a")?;
        let description_selector = parse_selector("div.description-summary")?;
        let image_selector = parse_selector("div.summary_image img")?;
        let item_selector = parse_selector("div.post-content_item")?;
        let heading_selector = parse_selector("h5")?;
        let status_selector = parse_selector("div.summary-content")?;

        let author = html::elements_text(info.select(&author_selector));
        let artist = html::elements_text(info.select(&artist_selector));
        let genres: Vec<String> = info
            .select(&genre_selector)
            .map(jsoup_text)
            .filter(|g| !g.is_empty())
            .collect();
        let status_text = info
            .select(&item_selector)
            .find(|item| {
                item.select(&heading_selector)
                    .any(|heading| jsoup_text(heading).to_lowercase().contains("estado"))
            })
            .map_or_else(String::new, |item| {
                html::elements_text(item.select(&status_selector))
            });
        let description = html::elements_text(doc.select(&description_selector));
        let thumbnail_url = doc
            .select(&image_selector)
            .next()
            .map(|image| lazy_url(&base, image));

        Ok(SManga {
            title: manga.title.clone(),
            author: Some(author),
            artist: Some(artist),
            genres,
            status: parse_status(&status_text),
            description: Some(description),
            thumbnail_url,
            initialized: true,
            ..SManga::default()
        })
    }

    async fn fetch_chapter_list(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let base = Self::manga_url(manga);
        let url = format!("{}/ajax/chapters/", base.strip_suffix('/').unwrap_or(&base));
        let response = self
            .net
            .send(
                Request::post(url, Vec::new())
                    .header("Content-Type", "application/x-www-form-urlencoded"),
            )
            .await?
            .success()?;
        let base = response_base(&response.url)?;
        let doc = Html::parse_document(&response.text());
        let item_selector = parse_selector("li.wp-manga-chapter")?;
        let link_selector = parse_selector("a")?;
        let date_selector = parse_selector("span.chapter-release-date i")?;

        let mut chapters = Vec::new();
        for item in doc.select(&item_selector) {
            let link = item
                .select(&link_selector)
                .next()
                .ok_or_else(|| SourceError::Other("missing a in a chapter item".to_owned()))?;
            let mut chapter_url = Url::parse(&abs_url(&base, link, "href"))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            chapter_url
                .query_pairs_mut()
                .clear()
                .append_pair("style", "list");
            let name = jsoup_text(link);
            let date_upload = item
                .select(&date_selector)
                .next()
                .map(jsoup_text)
                .map_or(0, |text| parse_date(&text));
            chapters.push(SChapter {
                url: strip_domain(chapter_url.as_str()),
                name,
                date_upload,
                ..SChapter::default()
            });
        }
        Ok(chapters)
    }
}

fn response_base(url: &str) -> Result<Url, SourceError> {
    Url::parse(url).map_err(|error| SourceError::Other(error.to_string()))
}

fn parse_status(text: &str) -> i32 {
    let lower = text.to_lowercase();
    if lower.contains("ongoing") || lower.contains("emisión") || lower.contains("emision") {
        1
    } else if lower.contains("completado") || lower.contains("finalizado") {
        2
    } else {
        0
    }
}

fn parse_date(raw: &str) -> i64 {
    let text = raw.trim();
    let Some((month, rest)) = text.split_once(' ') else {
        return 0;
    };
    let Some((day, year)) = rest.split_once(", ") else {
        return 0;
    };
    let Some(month_index) = SPANISH_MONTHS
        .iter()
        .position(|name| name.eq_ignore_ascii_case(month.trim_end_matches('.')))
    else {
        return 0;
    };
    let (Ok(day), Ok(year)) = (day.parse::<u32>(), year.parse::<i32>()) else {
        return 0;
    };
    let Ok(month) = u32::try_from(month_index + 1) else {
        return 0;
    };
    NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(*byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn listing_url(page: i32, order: &str) -> String {
    let page_path = if page > 1 {
        format!("page/{page}/")
    } else {
        String::new()
    };
    format!("{BASE_URL}/{page_path}?s=&post_type=wp-manga&m_orderby={order}")
}

fn search_url(page: i32, query: &str, changes: &[FilterChange]) -> String {
    let state = search_state(changes);
    let mut url = if page > 1 {
        format!("{BASE_URL}/page/{page}/")
    } else {
        format!("{BASE_URL}/")
    };
    let _formatted = write!(url, "?s={}&post_type=wp-manga", encode_component(query));
    if !state.author.is_empty() {
        let _formatted = write!(url, "&author={}", encode_component(&state.author));
    }
    if !state.release.is_empty() {
        let _formatted = write!(url, "&release={}", encode_component(&state.release));
    }
    let order = SORT_LABELS.get(state.sort).map_or("", |(_, value)| *value);
    if !order.is_empty() {
        let _formatted = write!(url, "&m_orderby={order}");
    }
    for status in state.included_statuses() {
        let _formatted = write!(url, "&status[]={status}");
    }
    for genre in state.included_genres() {
        let _formatted = write!(url, "&genre[]={genre}");
    }
    url
}

#[async_trait]
impl Source for Ikuhentai {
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
        self.parse_manga_list(&listing_url(page, "views")).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.parse_manga_list(&listing_url(page, "latest")).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.parse_manga_list(&search_url(page, query, filters))
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let updated = if fetch_details {
            self.fetch_details(&manga).await?
        } else {
            manga.clone()
        };
        let chapter_list = if fetch_chapters {
            self.fetch_chapter_list(&manga).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&Self::chapter_url(chapter)).await?;
        let image_selector = parse_selector("div.reading-content img")?;
        Ok(doc
            .select(&image_selector)
            .enumerate()
            .filter_map(|(index, image)| {
                let url = lazy_url(&base, image);
                (!url.is_empty()).then(|| Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(url),
                    music_key: None,
                })
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_urls_follow_the_original_shape() {
        assert_eq!(
            listing_url(1, "views"),
            "https://ikuhentai.net/?s=&post_type=wp-manga&m_orderby=views"
        );
        assert_eq!(
            listing_url(2, "latest"),
            "https://ikuhentai.net/page/2/?s=&post_type=wp-manga&m_orderby=latest"
        );
    }

    #[test]
    fn search_urls_carry_the_query_and_page() {
        assert_eq!(
            search_url(1, "love", &[]),
            "https://ikuhentai.net/?s=love&post_type=wp-manga"
        );
        assert_eq!(
            search_url(2, "love", &[]),
            "https://ikuhentai.net/page/2/?s=love&post_type=wp-manga"
        );
        assert_eq!(
            search_url(
                1,
                "",
                &[FilterChange {
                    position: 2,
                    select_state: Some(1),
                    ..FilterChange::default()
                }]
            ),
            "https://ikuhentai.net/?s=&post_type=wp-manga&m_orderby=latest"
        );
    }

    #[test]
    fn search_urls_add_text_status_and_genre_filters() {
        let url = search_url(
            1,
            "",
            &[
                FilterChange {
                    position: 0,
                    text_state: Some("Kemuri".to_owned()),
                    ..FilterChange::default()
                },
                FilterChange {
                    position: 3,
                    group_change: Some(Box::new(FilterChange {
                        position: 1,
                        tri_state: Some(ext_common::api::TriState::Include),
                        ..FilterChange::default()
                    })),
                    ..FilterChange::default()
                },
                FilterChange {
                    position: 4,
                    group_change: Some(Box::new(FilterChange {
                        position: 0,
                        tri_state: Some(ext_common::api::TriState::Include),
                        ..FilterChange::default()
                    })),
                    ..FilterChange::default()
                },
            ],
        );
        assert_eq!(
            url,
            "https://ikuhentai.net/?s=&post_type=wp-manga&author=Kemuri&status[]=on-going&genre[]=ahegao"
        );
    }

    #[test]
    fn statuses_map_to_the_site_labels() {
        assert_eq!(parse_status("Ongoing"), 1);
        assert_eq!(parse_status("En emisión"), 1);
        assert_eq!(parse_status("Completado"), 2);
        assert_eq!(parse_status("Finalizado"), 2);
        assert_eq!(parse_status(""), 0);
    }

    #[test]
    fn dates_use_spanish_month_names() {
        let millis = parse_date("octubre 5, 2018");
        let local = Local
            .timestamp_millis_opt(millis)
            .single()
            .map(|date| date.format("%Y-%m-%d %H:%M:%S").to_string());
        assert_eq!(local.as_deref(), Some("2018-10-05 00:00:00"));
        assert_eq!(parse_date("5 de octubre"), 0);
        assert_eq!(parse_date("octubre 5 2018"), 0);
        assert_eq!(parse_date(""), 0);
    }
}
