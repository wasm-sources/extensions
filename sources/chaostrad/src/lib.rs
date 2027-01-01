#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::{Element, ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://chaostrad.fr";
const SOURCE_ID: i64 = 7_263_540_291_758_019_148;

pub struct ChaosTrad {
    info: SourceInfo,
    net: Net,
}

impl ChaosTrad {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "ChaosTrad".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("ChaosTrad ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get(&self, url: String) -> Result<Response, SourceError> {
        self.net.send(Request::get(url)).await?.success()
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.get(url).await?;
        let doc = Html::parse_document(&response.text());
        let base = parse_base(&response.url)?;
        Ok((doc, base))
    }

    async fn parse_catalog(&self) -> Result<Vec<SManga>, SourceError> {
        let anchor_sel = parse_selector("a[href]")?;
        let main_sel = parse_selector("#comics-main")?;
        let (links, base): (Vec<(String, String)>, Url) = {
            let (document, base) = self.get_document(format!("{BASE_URL}/")).await?;
            let submenu = document
                .select(&main_sel)
                .next()
                .and_then(|main| main.next_sibling_element());
            let links = submenu.map_or_else(Vec::new, |submenu| {
                submenu
                    .select(&anchor_sel)
                    .map(|link| {
                        (
                            link.attr("href").unwrap_or_default().trim().to_owned(),
                            normalize_series_title(link.attr("title").unwrap_or_default()),
                        )
                    })
                    .collect()
            });
            (links, base)
        };
        let mut manga_list = Vec::new();
        let mut added_urls = HashSet::new();
        let h1_sel = parse_selector("h1")?;
        let title_sel = Selector::parse("title").ok();
        for (href, title) in links {
            let href = href.as_str();
            if href.starts_with("/comics/") {
                if added_urls.insert(href.to_owned()) {
                    manga_list.push(catalog_entry(&title, href));
                }
            } else if href.starts_with("/search/") {
                let (sub_doc, sub_url) = self.get_document(format!("{BASE_URL}{href}")).await?;
                let final_path = sub_url.path().to_owned();
                if final_path.starts_with("/search/") {
                    Self::collection_series(&sub_doc, &base, &mut manga_list, &mut added_urls)?;
                } else {
                    let parts: Vec<&str> = final_path.split('/').collect();
                    let series_path = if parts.len() >= 4
                        && *parts.get(1).ok_or(SourceError::NotFound)? == "comics"
                    {
                        format!("/comics/{}", *parts.get(2).ok_or(SourceError::NotFound)?)
                    } else {
                        final_path
                    };
                    if added_urls.insert(series_path.clone()) {
                        let heading = sub_doc
                            .select(&h1_sel)
                            .next()
                            .map(jsoup_text)
                            .or_else(|| {
                                title_sel
                                    .as_ref()
                                    .and_then(|sel| sub_doc.select(sel).next())
                                    .map(jsoup_text)
                            })
                            .unwrap_or_default();
                        let series_title = normalize_series_title(&heading);
                        let series_title = if series_title.is_empty() {
                            title
                        } else {
                            series_title
                        };
                        manga_list.push(catalog_entry(&series_title, &series_path));
                    }
                }
            }
        }
        Ok(manga_list)
    }

    fn collection_series(
        doc: &Html,
        base: &Url,
        manga_list: &mut Vec<SManga>,
        added_urls: &mut HashSet<String>,
    ) -> Result<(), SourceError> {
        let link_sel = parse_selector("a.comic-link[href]")?;
        for link in doc.select(&link_sel) {
            let Some(absolute) = absolute_href(base, link) else {
                continue;
            };
            let col_href = absolute.strip_prefix(BASE_URL).unwrap_or(&absolute);
            let series_path = if col_href.starts_with("/comics/") {
                match col_href.split('/').nth(2) {
                    Some(slug) => format!("/comics/{slug}"),
                    None => continue,
                }
            } else if col_href.starts_with("/search/") {
                col_href.to_owned()
            } else {
                continue;
            };
            if added_urls.insert(series_path.clone()) {
                let title = normalize_series_title(link.attr("title").unwrap_or_default());
                manga_list.push(catalog_entry(&title, &series_path));
            }
        }
        Ok(())
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url.to_owned()).await?.into_fetched())
    }
}

fn catalog_entry(title: &str, url: &str) -> SManga {
    SManga {
        url: url.to_owned(),
        title: Some(title.to_owned()),
        ..SManga::default()
    }
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_base(response_url: &str) -> Result<Url, SourceError> {
    Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))
}

fn origin(base: &Url) -> String {
    let mut out = format!(
        "{}://{}",
        base.scheme(),
        base.host_str().unwrap_or_default()
    );
    if let Some(port) = base.port() {
        out.push(':');
        out.push_str(&port.to_string());
    }
    out
}

fn absolute_href(base: &Url, element: ElementRef<'_>) -> Option<String> {
    let value = element.attr("href")?.trim();
    if value.is_empty() {
        return None;
    }
    if value.starts_with("http://") || value.starts_with("https://") {
        return Some(value.to_owned());
    }
    if value.starts_with('/') {
        return Some(format!("{}{value}", origin(base)));
    }
    base.join(value).ok().map(Into::into)
}

fn abs_src(base: &Url, element: ElementRef<'_>) -> String {
    let Some(value) = element
        .attr("src")
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return String::new();
    };
    if value.starts_with("http://") || value.starts_with("https://") {
        return value.to_owned();
    }
    if value.starts_with('/') {
        return format!("{}{value}", origin(base));
    }
    base.join(value).map_or_default(Into::into)
}

fn normalize_series_title(raw_title: &str) -> String {
    let without_instruction = raw_title
        .strip_prefix("Chapitre de ")
        .or_else(|| raw_title.strip_prefix("Voir le chapitre "))
        .unwrap_or(raw_title);
    without_instruction
        .rsplit_once(" #")
        .map_or(without_instruction, |(before, _)| before)
        .trim()
        .to_owned()
}

fn format_chapter_name(chapter_number: f32) -> String {
    let number = if chapter_number >= 0.0 && chapter_number.fract() == 0.0 {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "whole f32 chapter numbers are cast to i32 like the original"
        )]
        let whole = chapter_number as i64;
        whole.to_string()
    } else if chapter_number >= 0.0 {
        chapter_number.to_string()
    } else {
        "?".to_owned()
    };
    format!("#{number}")
}

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return 0;
    };
    NaiveDate::parse_from_str(raw, "%d.%m.%Y")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|naive| Local.from_local_datetime(&naive).single())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

#[async_trait]
impl Source for ChaosTrad {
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
            mangas: self.parse_catalog().await?,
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
            .parse_catalog()
            .await?
            .into_iter()
            .filter(|manga| {
                manga
                    .title
                    .as_deref()
                    .unwrap_or_default()
                    .to_lowercase()
                    .contains(&needle)
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self.get(format!("{BASE_URL}{}", manga.url)).await?;
        let final_path = parse_base(&response.url)?.path().to_owned();
        let document = Html::parse_document(&response.text());
        let base = parse_base(&response.url)?;
        let title_sel = Selector::parse("title").ok();
        let image_sel = parse_selector("img.comic-image")?;
        let heading = document
            .select(&parse_selector("h1")?)
            .next()
            .map(jsoup_text)
            .or_else(|| {
                title_sel
                    .as_ref()
                    .and_then(|sel| document.select(sel).next())
                    .map(jsoup_text)
            })
            .unwrap_or_default();
        manga.title = Some(normalize_series_title(&heading));
        manga.thumbnail_url = document
            .select(&parse_selector("a.comic-link img[src*='_thumbnail']")?)
            .next()
            .map(|image| abs_src(&base, image))
            .or_else(|| {
                document
                    .select(&image_sel)
                    .next()
                    .map(|image| abs_src(&base, image))
            })
            .filter(|url| !url.is_empty());
        let chapter_sel = parse_selector("a.comic-link")?;
        let date_sel = parse_selector("p.release-date")?;
        let chapter_links: Vec<ElementRef<'_>> = document.select(&chapter_sel).collect();
        let chapters = if chapter_links.is_empty() {
            let number = final_path
                .rsplit('/')
                .next()
                .and_then(|part| part.parse::<f32>().ok())
                .unwrap_or(1.0);
            vec![SChapter {
                url: final_path,
                name: format_chapter_name(number),
                chapter_number: number,
                ..SChapter::default()
            }]
        } else {
            let mut chapters: Vec<SChapter> = chapter_links
                .iter()
                .map(|link| {
                    let href = link.attr("href").unwrap_or_default().trim();
                    let number = href
                        .rsplit('/')
                        .next()
                        .and_then(|part| part.parse::<f32>().ok())
                        .unwrap_or(-1.0);
                    SChapter {
                        url: href.to_owned(),
                        name: format_chapter_name(number),
                        chapter_number: number,
                        date_upload: parse_date(
                            link.select(&date_sel).next().map(jsoup_text).as_deref(),
                        ),
                        ..SChapter::default()
                    }
                })
                .collect();
            chapters.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
            chapters
        };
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
        Ok((
            manga.map(|manga| {
                format!(
                    "{BASE_URL}{}",
                    manga.url.split('?').next().unwrap_or_default()
                )
            }),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self
            .get_document(format!("{BASE_URL}{}", chapter.url))
            .await?;
        let image_sel = parse_selector("img.comic-image")?;
        Ok(document
            .select(&image_sel)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_src(&base, image)),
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
    fn series_titles_drop_instructions_and_chapter_suffixes() {
        assert_eq!(
            normalize_series_title("Chapitre de IDW [Série Principale]"),
            "IDW [Série Principale]"
        );
        assert_eq!(
            normalize_series_title("Voir le chapitre Sonic The Hedgehog #89"),
            "Sonic The Hedgehog"
        );
        assert_eq!(normalize_series_title("  Plain  "), "Plain");
    }

    #[test]
    fn chapter_names_follow_the_original() {
        assert_eq!(format_chapter_name(89.0), "#89");
        assert_eq!(format_chapter_name(12.5), "#12.5");
        assert_eq!(format_chapter_name(-1.0), "#?");
    }

    #[test]
    fn release_dates_are_local_midnights() {
        assert_eq!(parse_date(Some("21.11.2026")), 1_795_194_000_000);
        assert_eq!(parse_date(Some("3.12.2026")), 1_796_230_800_000);
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("yesterday")), 0);
    }

    #[test]
    fn absolute_paths_keep_spaces_and_unicode() {
        let doc = Html::parse_document(
            r#"<img src="/uploads/chapter_images/Sonic The Hedgehog-89/a_thumbnail.webp">"#,
        );
        let image = doc.select(&Selector::parse("img").unwrap()).next().unwrap();
        let base = Url::parse(BASE_URL).unwrap();
        assert_eq!(
            abs_src(&base, image),
            "https://chaostrad.fr/uploads/chapter_images/Sonic The Hedgehog-89/a_thumbnail.webp"
        );
    }
}
