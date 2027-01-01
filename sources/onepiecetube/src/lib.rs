mod html;
mod markdown;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{NaiveDate, TimeZone};
use chrono_tz::Europe::Berlin;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, jsoup_text};
use crate::markdown::element_to_markdown;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://onepiece.tube";
const SOURCE_ID: i64 = 6_778_522_848_114_647_271;
const SERIES: &str = "One Piece";
const SPIN_OFF: &str = "spin-off";
const LIST_SUFFIX: &str = "-mangaliste";
const STATUS_ONGOING: i32 = 1;
const DATE_FORMAT: &str = "%d.%m.%Y";

const LANGUAGES: &[(&str, &str)] = &[("jp", "Japanisch"), ("eng", "Englisch")];

pub struct OnePieceTube {
    info: SourceInfo,
    net: Net,
}

impl OnePieceTube {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "OnePiece-Tube".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("OnePiece-Tube ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn fetch_lists(&self) -> Result<Vec<SManga>, SourceError> {
        let (doc, base) = self
            .get_doc(&format!("{BASE_URL}/manga/{SPIN_OFF}{LIST_SUFFIX}"))
            .await?;
        let data: ListDto = page_data(&doc)?;
        let links = selector(&format!("a.dropdown-item[href$={LIST_SUFFIX}]"))?;
        let mut mangas = Vec::new();
        for link in doc.select(&links) {
            let href = abs_url(&base, link, "href");
            let slug = href
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .strip_suffix(LIST_SUFFIX)
                .unwrap_or_default()
                .to_owned();
            if slug == SPIN_OFF {
                for special in &data.specials {
                    let Some(series) = data
                        .entries
                        .iter()
                        .find(|entry| entry.specials_id == special.id)
                        .and_then(EntryDto::series)
                    else {
                        continue;
                    };
                    mangas.push(SManga {
                        url: format!("/manga/{SPIN_OFF}/{series}"),
                        title: Some(special.name.trim().to_owned()),
                        status: 0,
                        update_strategy: UpdateStrategy::AlwaysUpdate,
                        ..SManga::default()
                    });
                }
            } else {
                mangas.push(SManga {
                    url: format!("/manga/{slug}{LIST_SUFFIX}"),
                    title: Some(format!("{SERIES} {}", jsoup_text(link))),
                    status: 0,
                    update_strategy: UpdateStrategy::AlwaysUpdate,
                    ..SManga::default()
                });
            }
        }
        Ok(mangas)
    }

    fn manga_url(manga: &SManga) -> String {
        let path: Vec<&str> = manga.url.split('/').collect();
        let [_, _, slug, _, ..] = path.as_slice() else {
            return format!("{BASE_URL}{}", manga.url);
        };
        format!("{BASE_URL}/manga/{slug}{LIST_SUFFIX}")
    }

    async fn fetch_first_page(&self, url: &str) -> Result<Option<String>, SourceError> {
        let (doc, _) = self.get_doc(url).await?;
        let reader: Option<ReaderDto> = page_data_optional(&doc)?;
        Ok(reader.and_then(|reader| reader.chapter.pages.into_iter().next().map(|page| page.url)))
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn page_script(doc: &Html) -> Option<String> {
    let scripts = selector("script").ok()?;
    let script = doc
        .select(&scripts)
        .find(|script| script.text().collect::<String>().contains("window.__data"))?;
    let data: String = script.text().collect();
    let start = data.find('=')?;
    let rest = data.get(start + 1..)?.trim();
    Some(rest.strip_suffix(';').unwrap_or(rest).trim().to_owned())
}

fn page_data<T: serde::de::DeserializeOwned>(doc: &Html) -> Result<T, SourceError> {
    page_data_optional(doc)?.ok_or_else(|| SourceError::Other("missing page data".to_owned()))
}

fn page_data_optional<T: serde::de::DeserializeOwned>(
    doc: &Html,
) -> Result<Option<T>, SourceError> {
    let Some(raw) = page_script(doc) else {
        return Ok(None);
    };
    serde_json::from_str(&raw)
        .map(Some)
        .map_err(|error| SourceError::Other(format!("parse page data: {error}")))
}

fn parse_date(raw: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(raw.trim(), DATE_FORMAT) else {
        return 0;
    };
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Berlin
        .from_local_datetime(&midnight)
        .earliest()
        .map_or(0, |value| value.timestamp_millis())
}

#[derive(Deserialize)]
struct ListDto {
    category: CategoryDto,
    specials: Vec<SpecialDto>,
    entries: Vec<EntryDto>,
}

#[derive(Deserialize)]
struct CategoryDto {
    description: Option<String>,
    published: Option<String>,
}

#[derive(Deserialize)]
struct SpecialDto {
    id: i64,
    name: String,
}

#[derive(Deserialize)]
struct EntryDto {
    #[serde(rename = "name")]
    title: String,
    number: i64,
    #[serde(rename = "specials_id")]
    specials_id: i64,
    lang: String,
    #[serde(rename = "is_available")]
    is_available: bool,
    date: String,
    href: String,
}

impl EntryDto {
    fn series(&self) -> Option<String> {
        let parsed = Url::parse(&self.href).ok()?;
        parsed.path_segments()?.nth(2).map(str::to_owned)
    }

    fn to_schapter(&self) -> SChapter {
        let mut name = self.number.to_string();
        if self.title != "-" {
            name.push_str(" - ");
            name.push_str(&self.title);
        }
        if self.lang != "ger" {
            name.push_str(" (");
            name.push_str(language_name(&self.lang));
            name.push(')');
        }
        let chapter_number = self.number.to_string().parse::<f32>().unwrap_or(-1.0);
        SChapter {
            url: Url::parse(&self.href)
                .map_or_else(|_| self.href.clone(), |parsed| parsed.path().to_owned()),
            name,
            number: Some(self.number.to_string()),
            chapter_number,
            date_upload: parse_date(&self.date),
            ..SChapter::default()
        }
    }
}

fn language_name(lang: &str) -> &str {
    LANGUAGES
        .iter()
        .find(|(code, _)| *code == lang)
        .map_or(lang, |(_, name)| *name)
}

#[derive(Deserialize)]
struct ReaderDto {
    chapter: ReaderChapterDto,
}

#[derive(Deserialize)]
struct ReaderChapterDto {
    pages: Vec<PageDto>,
}

#[derive(Deserialize)]
struct PageDto {
    url: String,
}

fn spin_off_description(text: &str, title: &str) -> String {
    let marker = format!("<b>{title}</b>");
    text.split('●')
        .find(|part| part.contains(&marker))
        .map_or_else(|| text.to_owned(), str::to_owned)
}

fn description_markdown(html: Option<&str>, published: Option<&str>, base: &Url) -> Option<String> {
    let mut sections: Vec<String> = Vec::new();
    if let Some(html) = html {
        let fragment = Html::parse_fragment(html);
        let body = fragment.root_element();
        let markdown = element_to_markdown(body, base);
        let markdown = markdown.trim();
        if !markdown.is_empty() {
            sections.push(markdown.to_owned());
        }
    }
    if let Some(published) = published.map(str::trim).filter(|value| !value.is_empty()) {
        sections.push(format!("**Erstausgabe:** {published}"));
    }
    if sections.is_empty() {
        None
    } else {
        Some(sections.join("\n\n"))
    }
}

fn parse_status(doc: &Html) -> Result<i32, SourceError> {
    let headings = selector("h6")?;
    let Some(paragraph) = doc
        .select(&headings)
        .filter(|heading| jsoup_text(*heading).contains("Status"))
        .find_map(|heading| {
            heading
                .next_siblings()
                .find_map(ElementRef::wrap)
                .filter(|sibling| sibling.value().name() == "p")
        })
    else {
        return Ok(0);
    };
    Ok(if jsoup_text(paragraph) == "laufend" {
        STATUS_ONGOING
    } else {
        0
    })
}

#[async_trait]
impl Source for OnePieceTube {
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
        Ok(MangasPage {
            mangas: self.fetch_lists().await?,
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
        let mangas = self
            .fetch_lists()
            .await?
            .into_iter()
            .filter(|manga| {
                manga
                    .title
                    .as_deref()
                    .is_some_and(|title| title.to_lowercase().contains(&needle))
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (data, base, status) = {
            let (doc, base) = self.get_doc(&Self::manga_url(&manga)).await?;
            let data: ListDto = page_data(&doc)?;
            let status = parse_status(&doc)?;
            (data, base, status)
        };
        let series = manga.url.split('/').nth(3).map(str::to_owned);
        let entries: Vec<&EntryDto> = data
            .entries
            .iter()
            .filter(|entry| {
                entry.is_available
                    && series
                        .as_deref()
                        .is_none_or(|s| entry.series().as_deref() == Some(s))
            })
            .collect();
        let html = data
            .category
            .description
            .as_deref()
            .map(|text| match &series {
                None => text.to_owned(),
                Some(_) => spin_off_description(text, manga.title.as_deref().unwrap_or_default()),
            });
        let thumbnail_url = if fetch_details {
            let oldest = entries.iter().min_by_key(|entry| entry.number);
            match oldest {
                Some(entry) => self.fetch_first_page(&entry.href).await?,
                None => None,
            }
        } else {
            manga.thumbnail_url.clone()
        };
        let details = SManga {
            url: manga.url.clone(),
            title: manga.title.clone(),
            extra_info: data
                .category
                .published
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(|v| ext_common::api::ExtraInfo {
                    label: "Erstausgabe".to_owned(),
                    value: v.to_owned(),
                })
                .into_iter()
                .collect(),
            description: description_markdown(
                html.as_deref(),
                data.category.published.as_deref(),
                &base,
            ),
            status,
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            ..SManga::default()
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: entries.iter().map(|entry| entry.to_schapter()).collect(),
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
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, _) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        let Some(reader) = page_data_optional::<ReaderDto>(&doc)? else {
            return Ok(Vec::new());
        };
        Ok(reader
            .chapter
            .pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.url),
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(number: i64, title: &str, lang: &str, date: &str) -> EntryDto {
        EntryDto {
            title: title.to_owned(),
            number,
            specials_id: 0,
            lang: lang.to_owned(),
            is_available: true,
            date: date.to_owned(),
            href: format!("https://onepiece.tube/manga/anime-comic/{number}/1"),
        }
    }

    #[test]
    fn chapter_names_follow_the_entry_fields() {
        assert_eq!(
            entry(10, "Film Z (Band 1)", "ger", "-").to_schapter().name,
            "10 - Film Z (Band 1)"
        );
        assert_eq!(entry(3, "-", "ger", "-").to_schapter().name, "3");
        assert_eq!(
            entry(5, "Titel", "jp", "-").to_schapter().name,
            "5 - Titel (Japanisch)"
        );
        assert_eq!(
            entry(5, "Titel", "spa", "-").to_schapter().name,
            "5 - Titel (spa)"
        );
    }

    #[test]
    fn chapter_urls_are_encoded_paths() {
        assert_eq!(
            entry(10, "-", "ger", "-").to_schapter().url,
            "/manga/anime-comic/10/1"
        );
    }

    #[test]
    fn dates_are_german_midnights() {
        assert_eq!(parse_date("03.10.2003"), 1_065_132_000_000);
        assert_eq!(parse_date("-"), 0);
        assert_eq!(parse_date("nope"), 0);
    }

    #[test]
    fn spin_off_descriptions_pick_their_paragraph() {
        let text = "● <b>Eins</b> erste Serie●  <b>Zwei</b> zweite Serie";
        assert_eq!(
            spin_off_description(text, "Zwei"),
            "  <b>Zwei</b> zweite Serie"
        );
        assert_eq!(spin_off_description(text, "Drei"), text);
    }

    #[test]
    fn manga_urls_keep_list_pages_and_map_spin_offs() {
        let list = SManga {
            url: "/manga/anime-comic-mangaliste".to_owned(),
            ..SManga::default()
        };
        assert_eq!(
            OnePieceTube::manga_url(&list),
            "https://onepiece.tube/manga/anime-comic-mangaliste"
        );
        let spin_off = SManga {
            url: "/manga/spin-off/one-piece-party".to_owned(),
            ..SManga::default()
        };
        assert_eq!(
            OnePieceTube::manga_url(&spin_off),
            "https://onepiece.tube/manga/spin-off-mangaliste"
        );
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
