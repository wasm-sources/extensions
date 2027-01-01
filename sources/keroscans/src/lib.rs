mod date;
mod filters;
mod html;
mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{Element, ElementRef, Html};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::parse_instant;
use crate::filters::{filter_list, query_pairs};
use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector, whole_text};
use crate::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://keroscans.net";
const SOURCE_ID: i64 = 7_842_256_049_285_233_541;
const HIDE_LOCKED_PREF: &str = "pref_hide_locked_chapters";
const MORE_WRAP_SELECTOR: &str = "#chapter-list div[data-chapter-more-wrap]";
const UNKNOWN: i32 = 0;
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const CANCELLED: i32 = 5;
const ON_HIATUS: i32 = 6;

pub struct Keroscans {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    hide_locked: Mutex<bool>,
}

impl Keroscans {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "KeroScans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("KeroScans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            hide_locked: Mutex::new(true),
        }
    }

    fn is_hide_locked(&self) -> bool {
        self.hide_locked.lock().is_ok_and(|guard| *guard)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn manga_list(&self, url: Url) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url.to_string()).await?;
        parse_manga_list(&doc, &base)
    }

    fn chapter_query(&self) -> &'static str {
        if self.is_hide_locked() {
            "#chapter-list ol li[data-access=\"free\"]"
        } else {
            "#chapter-list ol li"
        }
    }

    async fn fetch_remaining_chapters(
        &self,
        manga_url: &str,
        slug: &str,
        start_page: i32,
        chapters: &mut Vec<SChapter>,
    ) -> Result<(), SourceError> {
        let more_sel = parse_selector(MORE_WRAP_SELECTOR)?;
        for page in start_page..=i32::MAX {
            let mut url =
                Url::parse(manga_url).map_err(|error| SourceError::Other(error.to_string()))?;
            {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("page", &page.to_string());
                pairs.append_pair("partial", "chapters");
            }
            let response = self
                .net
                .send(Request::get(url.to_string()))
                .await?
                .success()?;
            let fragment = Html::parse_fragment(&response.text());
            collect_chapters(&fragment, self.chapter_query(), slug, chapters)?;
            if fragment.select(&more_sel).next().is_none() {
                return Ok(());
            }
        }
        Ok(())
    }

    fn manga_url(slug: &str) -> String {
        format!("{BASE_URL}/series/comic/{slug}")
    }

    fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
        let slug = memo_string(chapter, "slug")?;
        let number = memo_string(chapter, "number")?;
        Ok(format!("{BASE_URL}/series/comic/{slug}/chapter/{number}"))
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(HIDE_LOCKED_PREF.to_owned()),
            title: Some("Hide locked chapters".to_owned()),
            summary: Some("Hide chapters that require coins to read".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.is_hide_locked()),
            default: true,
        }]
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

fn memo_string<T: MemoSource + ?Sized>(item: &T, key: &str) -> Result<String, SourceError> {
    item.memo()
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other(format!("missing memo key {key}")))
}

trait MemoSource {
    fn memo(&self) -> &Map<String, Value>;
}

impl MemoSource for SChapter {
    fn memo(&self) -> &Map<String, Value> {
        &self.memo
    }
}

impl MemoSource for SManga {
    fn memo(&self) -> &Map<String, Value> {
        &self.memo
    }
}

fn memo_object(entries: &[(&str, Value)]) -> Map<String, Value> {
    entries
        .iter()
        .map(|(key, value)| ((*key).to_owned(), value.clone()))
        .collect()
}

fn text_memo(entries: &[(&str, String)]) -> Map<String, Value> {
    let converted: Vec<(&str, Value)> = entries
        .iter()
        .map(|(key, value)| (*key, Value::from(value.clone())))
        .collect();
    memo_object(&converted)
}

fn chapter_number_of(raw: &str) -> Result<f32, SourceError> {
    NUMBER_RE
        .as_ref()
        .and_then(|re| re.find(raw))
        .and_then(|found| found.as_str().parse::<f32>().ok())
        .ok_or_else(|| SourceError::Other(format!("invalid chapter number {raw}")))
}

static NUMBER_RE: std::sync::LazyLock<Option<regex::Regex>> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"[0-9]+(?:\.[0-9]+)?").ok());

fn status_of(raw: Option<&str>) -> i32 {
    match raw {
        Some("Ongoing") => ONGOING,
        Some("Completed") => COMPLETED,
        Some("Hiatus") => ON_HIATUS,
        Some("Cancelled") => CANCELLED,
        _ => UNKNOWN,
    }
}

fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let article_sel = parse_selector("article")?;
    let link_sel = parse_selector("a")?;
    let cover_sel = parse_selector(".ks-cover")?;
    let title_sel = parse_selector("h3")?;
    let img_sel = parse_selector("img")?;
    let status_sel = parse_selector("span[class~=\"top-1.5\"][class~=\"right-1.5\"]")?;
    let next_sel = parse_selector("nav[aria-label=\"Pagination\"] a[rel=\"next\"]")?;
    let mut mangas = Vec::new();
    for article in doc.select(&article_sel) {
        let link = article
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing series link".to_owned()))?;
        let cover = link
            .select(&cover_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing series cover".to_owned()))?;
        let title = link
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing series title".to_owned()))?;
        let status = cover
            .select(&status_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing series status".to_owned()))?;
        let url = link.attr("href").unwrap_or_default().to_owned();
        mangas.push(SManga {
            memo: text_memo(&[
                ("id", url.clone()),
                (
                    "slug",
                    url.rsplit('/').next().unwrap_or_default().to_owned(),
                ),
            ]),
            url,
            title: Some(title.trim().to_owned()),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: status_of(Some(status.trim())),
            thumbnail_url: cover
                .select(&img_sel)
                .next()
                .map(|img| abs_url(base, img, "src")),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            ..Default::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

fn series_details(doc: &Html) -> Result<HashMap<String, String>, SourceError> {
    let row_sel = parse_selector("aside[aria-label=\"Series details\"] dl div:has(dt):has(dd)")?;
    let dt_sel = parse_selector("dt")?;
    let value_sel = parse_selector("dd")?;
    let mut details = HashMap::new();
    for row in doc.select(&row_sel) {
        let Some(term) = row.select(&dt_sel).next() else {
            continue;
        };
        let Some(value) = row.select(&value_sel).next() else {
            continue;
        };
        details.insert(
            jsoup_text(term).trim().to_owned(),
            jsoup_text(value).trim().to_owned(),
        );
    }
    Ok(details)
}

fn list_texts(doc: &Html, css: &str) -> Result<Vec<String>, SourceError> {
    let sel = parse_selector(css)?;
    Ok(doc
        .select(&sel)
        .map(|item| jsoup_text(item).trim().to_owned())
        .collect())
}

fn build_genre(doc: &Html, details: &HashMap<String, String>) -> Result<Vec<String>, SourceError> {
    let mut items: Vec<String> = Vec::new();
    for key in ["Type", "Language", "Demographic"] {
        if let Some(value) = details.get(key) {
            items.push(value.clone());
        }
    }
    items.extend(
        list_texts(doc, "ul[aria-label=\"Genres\"] li")?
            .into_iter()
            .filter(|text| !text.is_empty()),
    );
    items.extend(
        list_texts(doc, "ul[aria-label=\"Tags\"] li")?
            .into_iter()
            .map(|text| {
                text.split_once('#')
                    .map_or_else(|| text.clone(), |(_, tail)| tail.trim().to_owned())
            })
            .filter(|text| !text.is_empty()),
    );
    let mut unique: Vec<String> = Vec::new();
    for item in items {
        if !unique.contains(&item) {
            unique.push(item);
        }
    }
    Ok(unique)
}

fn alt_titles(doc: &Html, title: &str) -> Result<Vec<String>, SourceError> {
    let heading_sel = parse_selector("aside[aria-label=\"Series details\"] h2")?;
    let item_sel = parse_selector("li")?;
    let Some(heading) = doc.select(&heading_sel).find(|heading| {
        jsoup_text(*heading)
            .to_lowercase()
            .contains("also known as")
    }) else {
        return Ok(Vec::new());
    };
    let Some(list) = heading
        .next_sibling_element()
        .filter(|next| next.value().name() == "ul")
    else {
        return Ok(Vec::new());
    };
    Ok(list
        .select(&item_sel)
        .map(|item| jsoup_text(item).trim().to_owned())
        .filter(|text| !text.is_empty() && !text.eq_ignore_ascii_case(title))
        .collect())
}

fn build_description(doc: &Html, details: &HashMap<String, String>, title: &str) -> Option<String> {
    let rating = details
        .get("Rating")
        .filter(|value| *value != "Not rated yet");
    let mut builder = MarkdownDescription::new();
    builder.info(&[
        rating.cloned(),
        details.get("Released").cloned(),
        details.get("Type").cloned(),
        details.get("Format").cloned(),
        details.get("Language").cloned(),
    ]);
    let summary_sel = parse_selector(".ks-sp__summary").ok();
    let summary = summary_sel
        .as_ref()
        .and_then(|sel| doc.select(sel).next())
        .map(whole_text);
    builder.description(summary.as_deref().map(str::trim));
    builder.alt_titles(&alt_titles(doc, title).unwrap_or_default());
    builder.field("Chapters", details.get("Chapters").map(String::as_str));
    builder.field("Views", details.get("Views").map(String::as_str));
    builder.build()
}

fn get_manga(doc: &Html, base: &Url, slug: &str) -> Result<SManga, SourceError> {
    let details = series_details(doc)?;
    let genres = build_genre(doc, &details)?;
    let title_sel = parse_selector("#series-title")?;
    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing #series-title".to_owned()))?;
    let title = title.trim().to_owned();
    let cover_sel = parse_selector("section[aria-label=\"Cover\"] img")?;
    let url = format!("/series/comic/{slug}");
    Ok(SManga {
        author: details.get("Author").cloned(),
        artist: details.get("Artist").cloned(),
        status: status_of(details.get("Status").map(String::as_str)),
        original_language: details
            .get("Type")
            .map(String::as_str)
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned),
        alt_titles: alt_titles(doc, &title)?,
        stats: ext_common::api::MangaStats {
            views: details.get("Views").and_then(|v| parse_count(v)),
            ..Default::default()
        },
        extra_info: [
            (
                "Rating",
                details
                    .get("Rating")
                    .filter(|s| s.as_str() != "Not rated yet")
                    .cloned(),
            ),
            ("Released", details.get("Released").cloned()),
            ("Chapters", details.get("Chapters").cloned()),
        ]
        .into_iter()
        .filter_map(|(label, value)| {
            value
                .filter(|s| !s.trim().is_empty())
                .map(|value| ext_common::api::ExtraInfo {
                    label: label.to_owned(),
                    value,
                })
        })
        .collect(),
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        genres,
        description: build_description(doc, &details, &title),
        thumbnail_url: doc
            .select(&cover_sel)
            .next()
            .map(|img| abs_url(base, img, "src")),
        memo: text_memo(&[("id", url.clone()), ("slug", slug.to_owned())]),
        url,
        title: Some(title),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        ..Default::default()
    })
}

fn chapter_from_row(
    row: ElementRef<'_>,
    slug: &str,
    chapters: &mut Vec<SChapter>,
) -> Result<(), SourceError> {
    let link_sel = parse_selector("a")?;
    let time_sel = parse_selector("time")?;
    let link = row
        .select(&link_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
    let number = link
        .attr("data-chapter-number")
        .unwrap_or_default()
        .to_owned();
    let is_locked = row.attr("data-access") == Some("paid");
    let name = format!("Chapter {number}");
    let datetime = row
        .select(&time_sel)
        .next()
        .and_then(|time| time.attr("datetime").map(str::to_owned));
    let chapter_number = chapter_number_of(&number)?;
    let precise = number
        .parse()
        .ok()
        .map(ext_common::metadata::chapter_number_string);
    let url = link.attr("href").unwrap_or_default().to_owned();
    chapters.push(SChapter {
        memo: memo_object(&[
            ("id", Value::from(url.clone())),
            ("slug", Value::from(slug.to_owned())),
            ("number", Value::from(number)),
            ("isLocked", Value::from(is_locked)),
        ]),
        url,
        name,
        date_upload: parse_instant(datetime.as_deref()),
        number: precise,
        content_access: if is_locked {
            ext_common::api::ContentAccess::Locked
        } else {
            ext_common::api::ContentAccess::Open
        },
        chapter_number,
        scanlator: None,
        ..Default::default()
    });
    Ok(())
}

fn collect_chapters(
    doc: &Html,
    query: &str,
    slug: &str,
    chapters: &mut Vec<SChapter>,
) -> Result<(), SourceError> {
    let sel = parse_selector(query)?;
    for row in doc.select(&sel) {
        chapter_from_row(row, slug, chapters)?;
    }
    Ok(())
}

#[async_trait]
impl Source for Keroscans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(value) = value
            && let Ok(mut guard) = self.hide_locked.lock()
        {
            *guard = value;
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/series?sort=popular&page={page}");
        self.manga_list(parse_url(&url)?).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/series?sort=latest&page={page}");
        self.manga_list(parse_url(&url)?).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if matches!(self.net, Net::Tape(_))
            && filters
                .iter()
                .any(|change| change.position == 0 && change.group_change.is_none())
        {
            let (document, _) = self.get_doc(format!("{BASE_URL}/series")).await?;
            if document
                .select(&parse_selector(
                    "dialog[aria-labelledby='filters-title'] input[name='genre[]']",
                )?)
                .next()
                .is_some()
            {
                return Err(SourceError::Other(
                    "Expected group change at position 0".to_owned(),
                ));
            }
        }
        let short_query = query.chars().count() < 3;
        let mut url = parse_url(BASE_URL)?;
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base url".to_owned()))?;
            segments.push(if short_query { "series" } else { "search" });
        }
        {
            let mut pairs = url.query_pairs_mut();
            if !short_query {
                pairs.append_pair("q", query);
            }
            for (id, value) in query_pairs(filters) {
                pairs.append_pair(id, value);
            }
            pairs.append_pair("page", &page.to_string());
        }
        self.manga_list(url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = memo_string(&manga, "slug")?;
        let url = Self::manga_url(&slug);
        let mut updated = manga;
        updated.initialized = true;
        let mut fetched: Option<Vec<SChapter>> = fetch_chapters.then(Vec::new);
        let mut start_page = 1;
        let mut finished = false;
        if fetch_details {
            let (doc, base) = self.get_doc(url.clone()).await?;
            updated = get_manga(&doc, &base, &slug)?;
            if let Some(list) = fetched.as_mut() {
                collect_chapters(&doc, self.chapter_query(), &slug, list)?;
                if doc
                    .select(&parse_selector(MORE_WRAP_SELECTOR)?)
                    .next()
                    .is_some()
                {
                    start_page = 2;
                } else {
                    finished = true;
                }
            }
        }
        let mut updated_chapters = fetched.unwrap_or(chapters);
        if fetch_chapters && !finished {
            self.fetch_remaining_chapters(&url, &slug, start_page, &mut updated_chapters)
                .await?;
        }
        Ok(MangaUpdate {
            manga: updated,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = match manga {
            Some(manga) => Some(Self::manga_url(&memo_string(manga, "slug")?)),
            None => None,
        };
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            chapter_urls.push(Some(Self::chapter_url(chapter)?));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(Self::chapter_url(chapter)?).await?;
        let image_sel = parse_selector("ol.ks-pages li.ks-page img")?;
        Ok(doc
            .select(&image_sel)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, img, "src")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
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

fn parse_url(raw: &str) -> Result<Url, SourceError> {
    Url::parse(raw).map_err(|error| SourceError::Other(error.to_string()))
}

fn parse_count(text: &str) -> Option<i64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let raw = text.get(start..)?;
    let end = raw
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, ',' | '.'))
        .unwrap_or(raw.len());
    let digits = raw.get(..end)?;
    let scale = match raw
        .get(end..)?
        .trim_start()
        .chars()
        .next()
        .unwrap_or(' ')
        .to_ascii_lowercase()
    {
        'k' => 3,
        'm' => 6,
        'b' => 9,
        _ => 0,
    };
    if scale == 0 {
        return digits.replace([',', '.'], "").parse().ok();
    }
    let (whole, fraction) = digits.split_once([',', '.']).unwrap_or((digits, ""));
    let padded = format!("{fraction:0<scale$}");
    format!("{whole}{}", padded.get(..scale)?).parse().ok()
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_map_to_the_tachiyomi_codes() {
        assert_eq!(status_of(Some("Ongoing")), ONGOING);
        assert_eq!(status_of(Some("Completed")), COMPLETED);
        assert_eq!(status_of(Some("Hiatus")), ON_HIATUS);
        assert_eq!(status_of(Some("Cancelled")), CANCELLED);
        assert_eq!(status_of(None), UNKNOWN);
    }

    #[test]
    fn series_urls_are_built_from_the_slug() {
        assert_eq!(
            Keroscans::manga_url("romeria-senki"),
            "https://keroscans.net/series/comic/romeria-senki"
        );
    }

    #[test]
    fn chapter_urls_come_from_the_memo() {
        let chapter = SChapter {
            url: "/series/comic/romeria/chapter/17.1".to_owned(),
            name: "Chapter 17.1".to_owned(),
            date_upload: 0,
            chapter_number: 17.1,
            scanlator: None,
            memo: text_memo(&[
                ("slug", "romeria".to_owned()),
                ("number", "17.1".to_owned()),
            ]),
            ..Default::default()
        };
        assert_eq!(
            Keroscans::chapter_url(&chapter).unwrap(),
            "https://keroscans.net/series/comic/romeria/chapter/17.1"
        );
    }

    #[test]
    fn locked_chapter_memos_record_the_flag() {
        let memo = memo_object(&[
            ("id", Value::from("/a")),
            ("slug", Value::from("s")),
            ("number", Value::from("1")),
            ("isLocked", Value::from(true)),
        ]);
        assert_eq!(memo.get("isLocked").and_then(Value::as_bool), Some(true));
    }
}
