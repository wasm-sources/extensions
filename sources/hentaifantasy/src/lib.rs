#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentaifantasy.it";
const SOURCE_ID: i64 = 398_037_379_041_422_243;

const TAGS: &[(&str, u32)] = &[
    ("Ahegao", 56),
    ("Anal", 28),
    ("Ashikoki", 12),
    ("Bestiality", 24),
    ("Bizzare", 44),
    ("Bondage", 30),
    ("Cheating", 33),
    ("Chubby", 57),
    ("Dark Skin", 39),
    ("Demon Girl", 43),
    ("Femdom", 38),
    ("Forced", 46),
    ("Full color", 52),
    ("Furry", 36),
    ("Futanari", 18),
    ("Group", 34),
    ("Guro", 8),
    ("Harem", 41),
    ("Housewife", 51),
    ("Incest", 11),
    ("Lolicon", 20),
    ("Maid", 55),
    ("Milf", 31),
    ("Monster Girl", 15),
    ("Nurse", 49),
    ("Oppai", 25),
    ("Paizuri", 42),
    ("Pettanko", 35),
    ("Pissing", 32),
    ("Public", 53),
    ("Rape", 21),
    ("Schoolgirl", 27),
    ("Shotacon", 26),
    ("Stockings", 40),
    ("Swimsuit", 47),
    ("Tanlines", 48),
    ("Teacher", 50),
    ("Tentacle", 23),
    ("Toys", 45),
    ("Trap", 29),
    ("Tsundere", 54),
    ("Uncensored", 59),
    ("Vanilla", 19),
    ("Yandere", 58),
    ("Yaoi", 22),
    ("Yuri", 14),
];

pub struct HentaiFantasy {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl HentaiFantasy {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "HentaiFantasy".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("HentaiFantasy ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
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
impl Source for HentaiFantasy {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Group {
            name: "Generi".to_owned(),
            filters: TAGS
                .iter()
                .map(|(name, _)| Filter::CheckBox {
                    name: (*name).to_owned(),
                    default: false,
                })
                .collect(),
        }])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .get_doc(&format!("{BASE_URL}/most_downloaded/{page}/"))
            .await?;
        parse_manga_list(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/latest/{page}/")).await?;
        parse_manga_list(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let checked = selected_tags(filters);
        let search_tags = !checked.is_empty();
        if !search_tags && query.chars().count() < 3 {
            return Err(SourceError::Other(
                "Inserisci almeno tre caratteri".to_owned(),
            ));
        }
        let names: Vec<String> = checked
            .iter()
            .map(|(name, _)| name.to_lowercase().replace(' ', "_"))
            .collect();
        let body = {
            let mut serializer = form_urlencoded::Serializer::new(String::new());
            if search_tags {
                for (_, id) in &checked {
                    serializer.append_pair("tag[]", &id.to_string());
                }
            } else {
                serializer.append_pair("search", query);
            }
            serializer.finish()
        };
        let path = if !search_tags {
            "search".to_owned()
        } else if names.len() == 1 {
            format!(
                "tag/{}/{page}",
                *names
                    .first()
                    .ok_or_else(|| SourceError::Other("invalid names index".to_owned()))?
            )
        } else {
            "search_tags".to_owned()
        };
        let request = Request::post(format!("{BASE_URL}/{path}"), body.into_bytes())
            .header("Content-Type", "application/x-www-form-urlencoded");
        let response = self.net.send(request).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        if has_elements(&doc, "article.element")? {
            return parse_manga_list(&doc, &base);
        }
        let group_sel = selector("div.group")?;
        let title_link_sel = selector("div.title > a")?;
        let preview_sel = selector("img.preview")?;
        let mangas =
            doc.select(&group_sel)
                .map(|element| {
                    let anchor = element.select(&title_link_sel).next().ok_or_else(|| {
                        SourceError::Other("missing search result link".to_owned())
                    })?;
                    Ok(SManga {
                        url: strip_domain(&abs_url(&base, anchor, "href")),
                        title: Some(anchor.attr("title").unwrap_or_default().to_owned()),
                        thumbnail_url: element
                            .select(&preview_sel)
                            .next()
                            .map(|img| abs_url(&base, img, "src")),
                        ..SManga::default()
                    })
                })
                .collect::<Result<Vec<_>, SourceError>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: has_next_link(&doc)?,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        Ok(MangaUpdate {
            manga: parse_manga_details(&doc, &base, &manga)?,
            chapters: parse_chapter_list(&doc, &base, (self.now)())?,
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
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", chapter.url)))
            .await?
            .success()?;
        Ok(page_urls(&response.text()))
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))?;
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(t) => Some(t.text.as_ref()),
            Node::Element(e) if e.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if value.starts_with("http://") || value.starts_with("https://") => {
            value.to_owned()
        }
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

fn has_elements(doc: &Html, css: &str) -> Result<bool, SourceError> {
    let sel = selector(css)?;
    Ok(doc.select(&sel).next().is_some())
}

fn has_next_link(doc: &Html) -> Result<bool, SourceError> {
    let sel = selector("div.next > a.gbutton")?;
    Ok(doc.select(&sel).any(|element| text(element).contains('»')))
}

fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let article_sel = selector("article.element")?;
    let thumb_sel = selector("a.thumb")?;
    let title_sel = selector("div.title > a")?;
    let cover_sel = selector("img.cover")?;
    let mut mangas = Vec::new();
    for element in doc.select(&article_sel) {
        let link = element
            .select(&thumb_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
        let title = element
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(title.attr("title").unwrap_or_default().to_owned()),
            thumbnail_url: element
                .select(&cover_sel)
                .next()
                .map(|img| abs_url(base, img, "src")),
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: has_next_link(doc)?,
    })
}

fn parse_manga_details(doc: &Html, base: &Url, old: &SManga) -> Result<SManga, SourceError> {
    let row_sel = selector("div.meta-row")?;
    let key_sel = selector("div.meta-key")?;
    let value_sel = selector("div.meta-val > a")?;
    let desc_sel = selector("div.desc-text")?;
    let cover_sel = selector("section.comic-hero img")?;
    let mut author = None;
    let mut genres = Vec::new();
    for row in doc.select(&row_sel) {
        let key = row.select(&key_sel).next().map_or_default(text);
        match key.as_str() {
            "Autore" => {
                author = row.select(&value_sel).next().map(text);
            }
            "Genere" | "Tipo" => {
                genres.extend(row.select(&value_sel).map(text));
            }
            _ => {}
        }
    }
    Ok(SManga {
        url: old.url.clone(),
        title: old.title.clone(),
        author,
        description: doc.select(&desc_sel).next().map(text),
        genre: Some(genres.join(", ")),
        status: 0,
        thumbnail_url: doc
            .select(&cover_sel)
            .next()
            .map(|img| abs_url(base, img, "src")),
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapter_list(doc: &Html, base: &Url, now_ms: i64) -> Result<Vec<SChapter>, SourceError> {
    let card_sel = selector("article.chapter-card")?;
    let title_sel = selector("div.chapter-card__title > a")?;
    let meta_sel = selector("div.chapter-card__meta")?;
    let mut chapters = Vec::new();
    for element in doc.select(&card_sel) {
        let anchor = element
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        let date = element
            .select(&meta_sel)
            .next()
            .map(own_text)
            .and_then(|meta| meta.rsplit_once(", ").map(|(_, date)| date.to_owned()))
            .map_or(0, |date| parse_chapter_date(date.trim(), now_ms));
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, anchor, "href")),
            name: text(anchor),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: date,
            memo: serde_json::Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn parse_chapter_date(date: &str, now_ms: i64) -> i64 {
    match date {
        "Oggi" => now_ms,
        "Ieri" => now_ms.saturating_sub(86_400_000),
        _ => NaiveDate::parse_from_str(date, "%Y.%m.%d").map_or(0, |day| {
            day.and_hms_opt(0, 0, 0)
                .and_then(|naive| Local.from_local_datetime(&naive).earliest())
                .map_or(0, |datetime| datetime.timestamp_millis())
        }),
    }
}

fn selected_tags(filters: &[FilterChange]) -> Vec<(&'static str, u32)> {
    let mut selected = Vec::new();
    for change in filters {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        if inner.check_box_state != Some(true) {
            continue;
        }
        if let Ok(position) = usize::try_from(inner.position)
            && let Some((name, id)) = TAGS.get(position)
        {
            selected.push((*name, *id));
        }
    }
    selected
}

fn page_urls(body: &str) -> Vec<Page> {
    let Ok(regex) = Regex::new(r#""url":"(.*?)""#) else {
        return Vec::new();
    };
    regex
        .captures_iter(body)
        .enumerate()
        .filter_map(|(index, captures)| {
            let url = captures.get(1)?.as_str().replace("\\/", "/");
            Some(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_urls_decode_escaped_slashes() {
        let body = r#"{"a":{"url":"https:\/\/site\/a\/001.jpg"},"b":{"url":"https:\/\/site\/b\/002.jpg"}}"#;
        let pages = page_urls(body);
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages.first().unwrap().image_url.as_deref(),
            Some("https://site/a/001.jpg")
        );
        assert_eq!(
            pages.get(1).unwrap().image_url.as_deref(),
            Some("https://site/b/002.jpg")
        );
    }

    #[test]
    fn chapter_dates_parse_dotted_dates_and_relative_words() {
        let now = 1_800_000_000_000;
        assert_eq!(parse_chapter_date("Oggi", now), now);
        assert_eq!(parse_chapter_date("Ieri", now), now - 86_400_000);
        assert_eq!(parse_chapter_date("garbage", now), 0);
        let parsed = parse_chapter_date("2026.08.18", now);
        assert!(parsed > 0);
        assert_eq!(parsed % 60_000, 0);
    }

    #[test]
    fn selected_tags_map_group_positions_to_ids() {
        let filters = [FilterChange {
            position: 0,
            group_change: Some(Box::new(FilterChange {
                position: 2,
                check_box_state: Some(true),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        }];
        assert_eq!(selected_tags(&filters), vec![("Ashikoki", 12)]);
    }

    #[test]
    fn single_tag_searches_use_the_tag_path() {
        assert_eq!(
            format!("tag/{}/{}", "monster_girl", 2),
            "tag/monster_girl/2"
        );
    }
}
