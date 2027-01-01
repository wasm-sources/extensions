mod html;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector, strip_domain};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://scantrad-union.com";
const SEARCH_DATA: &str = "YXNwX2dlbiU1QiU1RD10aXRsZSZjdXN0b21zZXQlNUIlNUQ9bWFuZ2E%3D";

pub struct ScantradUnion {
    info: SourceInfo,
    net: Net,
}

impl ScantradUnion {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 155_525_085_323_453_412,
                name: "Scantrad Union".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Scantrad Union ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let text = response
            .text()
            .replace("<template", "<div")
            .replace("</template>", "</div>");
        let doc = Html::parse_document(&text);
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
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE_URL}{}", manga.url)
}

fn chapter_url(chapter: &SChapter) -> String {
    format!("{BASE_URL}{}", chapter.url)
}

fn format_title(value: &str) -> String {
    value
        .strip_prefix("[Partenaire]")
        .unwrap_or(value)
        .trim()
        .to_owned()
}

fn format_number(value: &str) -> String {
    value.strip_prefix('#').unwrap_or(value).trim().to_owned()
}

fn style_url(style: &str) -> String {
    let rest = style
        .split_once("background:url('")
        .map_or(style, |(_, rest)| rest);
    rest.split_once("')")
        .map_or_else(|| rest.to_owned(), |(url, _)| url.to_owned())
}

fn parse_date(text: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(text, "%d-%m-%Y") else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(7 * 3600) else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|time| offset.from_local_datetime(&time).single())
        .map_or(0, |value| value.timestamp_millis())
}

fn map_status(status: &str) -> i32 {
    match status.trim().to_lowercase().as_str() {
        "en cours" => 1,
        "terminé" => 2,
        "licencié" => 3,
        _ => 0,
    }
}

fn to_manga(doc: &Html) -> Result<SManga, SourceError> {
    let title = doc
        .select(&parse_selector(".projet-description h2")?)
        .next()
        .map_or_default(jsoup_text);
    let status = doc
        .select(&parse_selector(".label.label-primary")?)
        .nth(2)
        .map_or_default(jsoup_text);
    let author = doc
        .select(&parse_selector("div.project-details a[href*=\"auteur\"]")?)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    Ok(SManga {
        title: Some(format_title(&title)),
        thumbnail_url: doc
            .select(&parse_selector(".projet-image img")?)
            .next()
            .and_then(|image| image.attr("src"))
            .map(str::to_owned),
        description: doc
            .select(&parse_selector(".sContent")?)
            .next()
            .map(jsoup_text),
        author: Some(author.clone()),
        artist: Some(author),
        status: map_status(&status),
        ..SManga::default()
    })
}

fn to_chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let items = parse_selector(".links-projects li")?;
    let number_selector = parse_selector(".chapter-number")?;
    let name_selector = parse_selector(".chapter-name")?;
    let chapter_selector = parse_selector(".name-chapter")?;
    let team_selector = parse_selector(".btnteam")?;
    let link_selector = parse_selector(".btnlel")?;
    let mut chapters = Vec::new();
    for item in doc.select(&items) {
        let number = item
            .select(&number_selector)
            .next()
            .map_or_default(jsoup_text);
        let date_text = item
            .select(&chapter_selector)
            .next()
            .and_then(|element| element.children().nth(2))
            .and_then(scraper::ElementRef::wrap)
            .map_or_default(jsoup_text);
        let chapter_name = item
            .select(&name_selector)
            .next()
            .map_or_default(jsoup_text);
        let links: Vec<_> = item.select(&link_selector).collect();
        let url = links
            .iter()
            .filter_map(|link| link.attr("href"))
            .find(|href| href.starts_with("https://scantrad-union.com/read/"))
            .or_else(|| links.iter().find_map(|link| link.attr("href")))
            .unwrap_or_default();
        let formatted_number = format_number(&number);
        let name = [formatted_number.as_str(), chapter_name.as_str()]
            .into_iter()
            .filter(|part| !part.trim().is_empty())
            .collect::<Vec<_>>()
            .join(" - ");
        let scanlator = item
            .select(&team_selector)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(" ");
        chapters.push(SChapter {
            url: strip_domain(url),
            name,
            date_upload: parse_date(&date_text),
            scanlator: Some(scanlator),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn encode_query(value: &str) -> String {
    let mut out = String::new();
    for byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(*byte));
        } else {
            out.push('%');
            let _formatted = write!(out, "{byte:02X}");
        }
    }
    out
}

fn search_url(query: &str) -> String {
    format!(
        "{BASE_URL}/?s={}&asp_active=1&p_asid=1&p_asp_data={SEARCH_DATA}",
        encode_query(query)
    )
}

#[async_trait]
impl Source for ScantradUnion {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, _base) = self.get_doc(&format!("{BASE_URL}/projets/")).await?;
        let cards = parse_selector(".index-top3-a")?;
        let title_selector = parse_selector(".index-top3-title")?;
        let background_selector = parse_selector(".index-top3-bg")?;
        let mangas = doc
            .select(&cards)
            .map(|element| SManga {
                title: Some(format_title(
                    &element
                        .select(&title_selector)
                        .map(jsoup_text)
                        .collect::<Vec<_>>()
                        .join(" "),
                )),
                url: strip_domain(element.attr("href").unwrap_or_default()),
                thumbnail_url: Some(style_url(
                    element
                        .select(&background_selector)
                        .next()
                        .and_then(|background| background.attr("style"))
                        .unwrap_or_default(),
                )),
                ..SManga::default()
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/")).await?;
        let columns = parse_selector(".dernieresmaj .colonne")?;
        let title_selector = parse_selector("a.text-truncate")?;
        let image_selector = parse_selector("img.attachment-thumbnail")?;
        let team_selector = parse_selector(".nomteam")?;
        let mangas = doc
            .select(&columns)
            .map(|column| {
                let title_link = column.select(&title_selector).next();
                let author = column
                    .select(&team_selector)
                    .next()
                    .map_or_default(jsoup_text);
                SManga {
                    title: title_link.map(|link| format_title(&jsoup_text(link))),
                    thumbnail_url: column
                        .select(&image_selector)
                        .next()
                        .map(|image| abs_url(&base, image, "src")),
                    author: Some(author.clone()),
                    artist: Some(author),
                    url: title_link
                        .and_then(|link| link.attr("href"))
                        .map_or_default(strip_domain),
                    ..SManga::default()
                }
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&search_url(query)).await?;
        let posts = parse_selector("article.post-outer")?;
        let title_selector = parse_selector("a.index-post-header-a")?;
        let image_selector = parse_selector("img.wp-post-image")?;
        let mut mangas = Vec::new();
        for post in doc.select(&posts) {
            let Some(title_link) = post.select(&title_selector).next() else {
                continue;
            };
            mangas.push(SManga {
                title: Some(format_title(&jsoup_text(title_link))),
                url: strip_domain(title_link.attr("href").unwrap_or_default()),
                thumbnail_url: post
                    .select(&image_selector)
                    .next()
                    .map(|image| abs_url(&base, image, "src")),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, _base) = self.get_doc(&manga_url(&manga)).await?;
        let mut details = to_manga(&doc)?;
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: to_chapters(&doc)?,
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
        let (doc, _base) = self.get_doc(&chapter_url(chapter)).await?;
        let images = parse_selector("#webtoon a img")?;
        let mut seen = std::collections::HashSet::new();
        Ok(doc
            .select(&images)
            .map(|image| {
                let data_src = image.attr("data-src").unwrap_or_default();
                if data_src.trim().is_empty() {
                    image.attr("src").unwrap_or_default()
                } else {
                    data_src
                }
            })
            .filter(|url| seen.insert((*url).to_owned()))
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url.to_owned()),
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
    fn titles_lose_the_partner_prefix() {
        assert_eq!(format_title("[Partenaire] Aiki "), "Aiki");
        assert_eq!(format_title(" Aiki "), "Aiki");
    }

    #[test]
    fn numbers_lose_their_hash() {
        assert_eq!(format_number("#98"), "98");
        assert_eq!(format_number(" 98 "), "98");
    }

    #[test]
    fn background_urls_come_from_the_inline_style() {
        assert_eq!(
            style_url("background:url('https://example.com/a.jpg') no-repeat"),
            "https://example.com/a.jpg"
        );
    }

    #[test]
    fn dates_are_the_start_of_the_day_in_the_recording_zone() {
        assert_eq!(parse_date("12-11-2018"), 1_541_955_600_000);
        assert_eq!(parse_date(""), 0);
    }

    #[test]
    fn search_urls_keep_the_asp_payload() {
        assert_eq!(
            search_url("love"),
            "https://scantrad-union.com/?s=love&asp_active=1&p_asid=1&p_asp_data=YXNwX2dlbiU1QiU1RD10aXRsZSZjdXN0b21zZXQlNUIlNUQ9bWFuZ2E%3D"
        );
    }

    #[test]
    fn statuses_are_mapped_from_french() {
        assert_eq!(map_status("En cours"), 1);
        assert_eq!(map_status("Terminé"), 2);
        assert_eq!(map_status("Licencié"), 3);
        assert_eq!(map_status("Indisponible"), 0);
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
