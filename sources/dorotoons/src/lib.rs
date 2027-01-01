mod date;
mod dto;
mod filters;
mod html;
mod markdown;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use scraper::{ElementRef, Html};
use serde_json::Map;
use sha2::{Digest, Sha256};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::parse_relative;
use crate::dto::ReaderDto;
use crate::filters::{Filters, filter_list};
use crate::html::{
    abs_url, base_url, document, jsoup_text, own_text, parse_selector, text_or_null,
};
use crate::markdown::Builder;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://dorotoons.com";
const SOURCE_ID: i64 = 436_321_842_284_221_700;
const HUMAN_PATH: &str = "/__human";
const HUMAN_CHECK_MESSAGE: &str = "Open in WebView to pass the site's check";
const PREF_CONTENT_FILTER: &str = "pref_content_filter";
const PREF_SHOW_LOCKED: &str = "pref_show_locked";
const PREF_DATA_SAVER: &str = "pref_data_saver";
const CONTENT_FILTERS: [(&str, &str); 3] = [("All", "all"), ("SFW", "sfw"), ("18+", "adult")];

#[derive(Default)]
struct Settings {
    content_filter: String,
    show_locked: bool,
    data_saver: bool,
}

pub struct Dorotoons {
    info: SourceInfo,
    net: Net,
    now: Clock,
    settings: Mutex<Settings>,
}

impl Dorotoons {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Doro Toons".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Doro Toons ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            settings: Mutex::new(Settings {
                content_filter: "all".to_owned(),
                ..Settings::default()
            }),
        }
    }

    fn content_filter(&self) -> String {
        self.settings.lock().map_or_else(
            |_| "all".to_owned(),
            |settings| settings.content_filter.clone(),
        )
    }

    fn show_locked(&self) -> bool {
        self.settings
            .lock()
            .is_ok_and(|settings| settings.show_locked)
    }

    fn data_saver(&self) -> bool {
        self.settings
            .lock()
            .is_ok_and(|settings| settings.data_saver)
    }

    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        let request = request.header("Cookie", format!("verso_cf={}", self.content_filter()));
        let response = self.net.send(request).await?;
        if path_of(&response.url).as_deref() == Some(HUMAN_PATH) {
            return self.pass_human_check(&response).await;
        }
        Ok(response)
    }

    async fn pass_human_check(&self, check: &Response) -> Result<Response, SourceError> {
        let (action, body) = human_check_submission(&check.text())?;
        let url = base_url(&check.url)?
            .join(&action)
            .map_err(|error| SourceError::Other(format!("human check action {action}: {error}")))?;
        let request = Request::post(url.to_string(), body)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Cookie", format!("verso_cf={}", self.content_filter()));
        let passed = self.net.send(request).await?;
        if path_of(&passed.url).as_deref() == Some(HUMAN_PATH) {
            return Err(SourceError::Other(HUMAN_CHECK_MESSAGE.to_owned()));
        }
        Ok(passed)
    }

    async fn get_listing(&self, url: String) -> Result<MangasPage, SourceError> {
        let response = self.send(Request::get(url)).await?.success()?;
        let (doc, base) = document(&response.url, &response.body)?;
        let mut mangas = Vec::new();
        for card in doc.select(&parse_selector("main .card")?) {
            if card_cover(card).is_none() {
                continue;
            }
            mangas.push(Self::parse_card(card, &base)?);
        }
        let has_next_page = doc
            .select(&parse_selector(".pager .here + a")?)
            .next()
            .is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn parse_card(card: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
        let cover = card_cover(card)
            .ok_or_else(|| SourceError::Other("card without a cover link".to_owned()))?;
        let href = abs_url(base, cover, "href");
        let url = base_url(&href)
            .ok()
            .and_then(|url| {
                url.path_segments()
                    .and_then(|mut segments| segments.nth(1))
                    .map(str::to_owned)
            })
            .ok_or_else(|| SourceError::Other(format!("invalid card href {href}")))?;
        let title = card
            .select(&parse_selector(".card-body h3")?)
            .next()
            .map_or_default(jsoup_text);
        let thumbnail_url = cover
            .select(&parse_selector("img")?)
            .next()
            .map(|img| abs_url(base, img, "src"));
        let genre =
            text_or_null(cover.select(&parse_selector(".cov-kind")?).next()).map(upper_first);
        let status = cover
            .select(&parse_selector(".cov-status")?)
            .next()
            .map(jsoup_text);
        Ok(SManga {
            url,
            title: Some(title),
            thumbnail_url,
            genre,
            status: parse_status(status.as_deref()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::default(),
            ..SManga::default()
        })
    }

    fn parse_details(document: &Html, base: &Url) -> Result<SManga, SourceError> {
        let main = document
            .select(&parse_selector(".sp-main")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing .sp-main".to_owned()))?;
        let title = main
            .select(&parse_selector("h1")?)
            .next()
            .map_or_default(jsoup_text);
        let thumbnail_url = document
            .select(&parse_selector(".sp-cover img")?)
            .next()
            .map(|img| abs_url(base, img, "src"));
        let mut genres: Vec<String> = fact(document, "Type").into_iter().collect();
        genres.extend(
            main.select(&parse_selector(".genres a.tag")?)
                .map(jsoup_text),
        );
        let mut seen: Vec<String> = Vec::new();
        genres.retain(|genre| {
            let fresh = !seen.contains(genre);
            if fresh {
                seen.push(genre.clone());
            }
            fresh
        });
        let genre = Some(genres.join(", ")).filter(|joined| !joined.is_empty());
        let status = parse_status(fact(document, "Status").as_deref());
        let score = main
            .select(&parse_selector(".sp-stat-score b")?)
            .next()
            .map(jsoup_text)
            .map(|text| text.strip_prefix('★').unwrap_or(&text).trim().to_owned())
            .and_then(|text| text.parse::<f64>().ok());
        let votes = main
            .select(&parse_selector(".sp-stat-score span")?)
            .next()
            .map(jsoup_text)
            .and_then(|text| {
                text.split(' ')
                    .next()
                    .map(|count| count.replace(',', ""))
                    .and_then(|count| count.parse::<i64>().ok())
            });
        let mut description = Builder::new();
        description.rating(score, 5.0, votes);
        description.info(&[
            fact(document, "Released"),
            fact(document, "New chapters").map(|value| format!("New chapters {value}")),
        ]);
        description.description_element(
            main.select(&parse_selector("#synopsis")?).next(),
            base,
            true,
        );
        let alt_titles: Vec<String> = main
            .select(&parse_selector(".aka-list > span")?)
            .map(jsoup_text)
            .collect();
        description.alt_titles(&alt_titles);
        Ok(SManga {
            url: String::new(),
            title: Some(title),
            thumbnail_url,
            description: description.build(),
            genre,
            status,
            original_language: fact(document, "Type")
                .as_deref()
                .and_then(ext_common::metadata::comic_type_language)
                .map(str::to_owned),
            rating: score.and_then(|value| {
                ext_common::metadata::rating_from_scale(
                    value,
                    5.0,
                    votes.and_then(|count| i32::try_from(count).ok()),
                )
            }),
            alt_titles,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::default(),
            ..SManga::default()
        })
    }

    fn parse_chapters(&self, document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
        let show_locked = self.show_locked();
        let now = (self.now)();
        let mut chapters = Vec::new();
        for link in document.select(&parse_selector("#chapterList .ch-cell > a.ch")?) {
            let locked = has_class(link, "ch-locked");
            if locked && !show_locked {
                continue;
            }
            let href = abs_url(base, link, "href");
            let url = base_url(&href).map_or_else(
                |_| String::new(),
                |url| {
                    url.path_segments().map_or_else(String::new, |segments| {
                        segments.skip(1).collect::<Vec<_>>().join("/")
                    })
                },
            );
            let main = link
                .select(&parse_selector(".ch-main > b")?)
                .next()
                .map_or_default(jsoup_text);
            let mut name = String::new();
            if locked {
                name.push_str("🔒 ");
            }
            name.push_str(&main);
            if let Some(title) = text_or_null(link.select(&parse_selector(".ch-title")?).next()) {
                name.push_str(" - ");
                name.push_str(&title);
            }
            let raw_number = link
                .parent()
                .and_then(ElementRef::wrap)
                .and_then(|cell| cell.attr("data-no"))
                .and_then(|number| number.parse::<f64>().ok());
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "SChapter.chapter_number is f32"
            )]
            let chapter_number = raw_number.map_or(-1.0, |value| value as f32);
            let number = raw_number.map(ext_common::metadata::chapter_number_string);
            let date_upload = link
                .select(&parse_selector(".when")?)
                .next()
                .map(jsoup_text)
                .map_or(0, |text| parse_relative(Some(&text), now));
            let content_access = if locked {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            };
            chapters.push(SChapter {
                url,
                name,
                chapter_number,
                number,
                content_access,
                scanlator: None,
                date_upload,
                memo: Map::default(),
                ..Default::default()
            });
        }
        Ok(chapters)
    }

    async fn fetch_page_urls(&self, chapter_url: &str) -> Result<Vec<Url>, SourceError> {
        let url = format!("{BASE_URL}/series/{chapter_url}?pages=1");
        let request = Request::get(url).header("Referer", chapter_page_url(chapter_url));
        let response = self.send(request).await?.success()?;
        if !is_json(&response) {
            return Err(SourceError::Other(
                "Locked chapter: sign in and unlock it in WebView".to_owned(),
            ));
        }
        let dto: ReaderDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("reader: {error}")))?;
        let base = base_url(&response.url)?;
        let data_saver = self.data_saver();
        dto.pages
            .iter()
            .map(|page| {
                let reference = if data_saver { &page.lite } else { &page.full };
                base.join(reference)
                    .map_err(|error| SourceError::Other(format!("page url {reference}: {error}")))
            })
            .collect()
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let (content_filter, show_locked, data_saver) = self.settings.lock().map_or_else(
            |_| ("all".to_owned(), false, false),
            |settings| {
                (
                    settings.content_filter.clone(),
                    settings.show_locked,
                    settings.data_saver,
                )
            },
        );
        vec![
            Preference::ListPreference {
                key: Some(PREF_CONTENT_FILTER.to_owned()),
                title: Some("Content filter".to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(content_filter),
                default: Some("all".to_owned()),
                entries: CONTENT_FILTERS
                    .iter()
                    .map(|(entry, _)| (*entry).to_owned())
                    .collect(),
                entry_values: CONTENT_FILTERS
                    .iter()
                    .map(|(_, value)| (*value).to_owned())
                    .collect(),
            },
            Preference::SwitchPreference {
                key: Some(PREF_SHOW_LOCKED.to_owned()),
                title: Some("Show early access chapters".to_owned()),
                summary: Some(
                    "Coin chapters, marked 🔒. Unlock them in WebView to read them.".to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(show_locked),
                default: false,
            },
            Preference::SwitchPreference {
                key: Some(PREF_DATA_SAVER.to_owned()),
                title: Some("Data saver".to_owned()),
                summary: Some("The site reader's lighter pages".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(data_saver),
                default: false,
            },
        ]
    }

    fn listing_url(page: i32, query: &str, filters: &Filters) -> String {
        let mut params = Vec::new();
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            params.push(("q", trimmed.to_owned()));
        }
        params.extend(filters.params());
        if page > 1 {
            params.push(("page", page.to_string()));
        }
        if params.is_empty() {
            format!("{BASE_URL}/browse")
        } else {
            let query: Vec<String> = params
                .iter()
                .map(|(name, value)| format!("{name}={}", encode(value)))
                .collect();
            format!("{BASE_URL}/browse?{}", query.join("&"))
        }
    }
}

fn chapter_page_url(chapter_url: &str) -> String {
    format!("{BASE_URL}/series/{chapter_url}")
}

fn path_of(url: &str) -> Option<String> {
    Url::parse(url).ok().map(|url| url.path().to_owned())
}

fn is_json(response: &Response) -> bool {
    response
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        .map(|(_, value)| value)
        .and_then(|value| value.split(';').next())
        .and_then(|value| value.split('/').nth(1))
        .is_some_and(|subtype| subtype.trim() == "json")
}

fn has_class(element: ElementRef<'_>, class: &str) -> bool {
    element
        .attr("class")
        .is_some_and(|classes| classes.split_whitespace().any(|name| name == class))
}

fn card_cover(card: ElementRef<'_>) -> Option<ElementRef<'_>> {
    card.children()
        .filter_map(ElementRef::wrap)
        .find(|child| child.value().name() == "a" && has_class(*child, "card-cover"))
}

fn fact(document: &Html, name: &str) -> Option<String> {
    let selector = parse_selector(".sp-facts dt").ok()?;
    for term in document.select(&selector) {
        if own_text(term) != name {
            continue;
        }
        let value = term
            .next_siblings()
            .find_map(ElementRef::wrap)
            .filter(|sibling| sibling.value().name() == "dd")
            .map(jsoup_text)
            .filter(|text| !text.is_empty());
        return value;
    }
    None
}

fn parse_status(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => 1,
        Some("completed") => 2,
        Some("hiatus") => 6,
        Some("dropped") => 5,
        _ => 0,
    }
}

fn upper_first(text: String) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => text,
    }
}

fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(char::from(byte)),
            b' ' => {
                let _formatted = write!(out, "%20");
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn human_check_submission(body: &str) -> Result<(String, Vec<u8>), SourceError> {
    let document = Html::parse_document(body);
    let missing = || SourceError::Other(HUMAN_CHECK_MESSAGE.to_owned());
    let form = document
        .select(&parse_selector("form#hcForm")?)
        .next()
        .ok_or_else(missing)?;
    let action = form.attr("action").ok_or_else(missing)?.to_owned();
    let input = |name: &str| -> Option<String> {
        form.select(&parse_selector(&format!("input[name={name}]")).ok()?)
            .next()?
            .attr("value")
            .map(str::to_owned)
    };
    let challenge = input("challenge").ok_or_else(missing)?;
    let next = input("next").unwrap_or_else(|| "/".to_owned());
    let bits = document
        .select(&parse_selector("script")?)
        .find_map(|script| solve_bits(&script.text().collect::<String>()))
        .ok_or_else(missing)?;
    let started = Instant::now();
    let nonce = solve(&challenge, bits);
    let elapsed = started.elapsed().as_millis();
    let body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("next", &next)
        .append_pair("challenge", &challenge)
        .append_pair("nonce", &nonce.to_string())
        .append_pair("t", &elapsed.to_string())
        .finish()
        .into_bytes();
    Ok((action, body))
}

fn solve_bits(script: &str) -> Option<u32> {
    let marker = "solve(";
    let start = script.find(marker)? + marker.len();
    let rest = &script[start..];
    let open = rest.find('"')?;
    let after_open = &rest[open + 1..];
    let close = after_open.find('"')?;
    let after = &after_open[close + 1..];
    let digits: String = after
        .chars()
        .skip_while(|ch| *ch == ',' || ch.is_whitespace())
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

fn solve(challenge: &str, bits: u32) -> u32 {
    let prefix = format!("{challenge}:");
    (0..=u32::MAX)
        .find(|nonce| {
            let mut digest = Sha256::new();
            digest.update(prefix.as_bytes());
            digest.update(nonce.to_string().as_bytes());
            let hash = digest.finalize();
            let mut prefix_bytes = [0; 8];
            for (dest, byte) in prefix_bytes.iter_mut().zip(hash) {
                *dest = byte;
            }
            u64::from_be_bytes(prefix_bytes).leading_zeros() >= bits
        })
        .unwrap_or(0)
}

#[async_trait]
impl Source for Dorotoons {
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
        match (position, value) {
            (0, PrefValue::Text(value)) => {
                if let Ok(mut settings) = self.settings.lock() {
                    settings.content_filter = value;
                }
            }
            (1, PrefValue::Bool(value)) => {
                if let Ok(mut settings) = self.settings.lock() {
                    settings.show_locked = value;
                }
            }
            (2, PrefValue::Bool(value)) => {
                if let Ok(mut settings) = self.settings.lock() {
                    settings.data_saver = value;
                }
            }
            _ => {}
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut filters = Filters::default();
        filters.apply(&[FilterChange {
            position: 0,
            select_state: Some(1),
            ..FilterChange::default()
        }]);
        self.get_listing(Self::listing_url(page, "", &filters))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_listing(Self::listing_url(page, "", &Filters::default()))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut filters = Filters::default();
        filters.apply(changes);
        self.get_listing(Self::listing_url(page, query, &filters))
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .send(Request::get(format!("{BASE_URL}/series/{}", manga.url)))
            .await?
            .success()?;
        let (document, base) = document(&response.url, &response.body)?;
        let mut details = Self::parse_details(&document, &base)?;
        details.url = manga.url;
        Ok(MangaUpdate {
            manga: details,
            chapters: self.parse_chapters(&document, &base)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/series/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(chapter_page_url(&chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let urls = self.fetch_page_urls(&chapter.url).await?;
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{url}#{}", chapter.url)),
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let (clean, chapter_url) = url.split_once('#').unwrap_or((url.as_str(), ""));
        let response = self.send(Request::get(clean.to_owned())).await?;
        let fetched = if response.code == 403 && !chapter_url.is_empty() {
            let resigned = self.resign_page(chapter_url, clean).await?;
            self.send(Request::get(resigned))
                .await?
                .success()?
                .into_fetched()
        } else {
            response.success()?.into_fetched()
        };
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .send(Request::get(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }
}

impl Dorotoons {
    async fn resign_page(&self, chapter_url: &str, stale: &str) -> Result<String, SourceError> {
        let page_id = stale.rsplit('/').next().unwrap_or_default();
        let page_id = page_id.split('-').next().unwrap_or_default();
        let urls = self.fetch_page_urls(chapter_url).await?;
        urls.into_iter()
            .find(|url| {
                url.path_segments()
                    .and_then(|mut segments| segments.next_back())
                    .is_some_and(|last| last.split('-').next() == Some(page_id))
            })
            .map(Into::into)
            .ok_or_else(|| SourceError::Other(format!("Page not found in chapter {chapter_url}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_listing_urls_in_the_original_order() {
        assert_eq!(
            Dorotoons::listing_url(1, "", &Filters::default()),
            "https://dorotoons.com/browse"
        );
        let mut filters = Filters::default();
        filters.apply(&[FilterChange {
            position: 0,
            select_state: Some(2),
            ..FilterChange::default()
        }]);
        assert_eq!(
            Dorotoons::listing_url(2, "dark hero", &filters),
            "https://dorotoons.com/browse?q=dark%20hero&sort=rated&page=2"
        );
    }

    #[test]
    fn recognises_relative_and_local_page_paths() {
        assert_eq!(
            path_of("https://dorotoons.com/__human"),
            Some("/__human".to_owned())
        );
        assert_eq!(path_of("not a url"), None);
    }

    #[test]
    fn extracts_the_proof_of_work_bits() {
        assert_eq!(solve_bits("x = solve(\"abc\", 22);"), Some(22));
        assert_eq!(solve_bits("nothing here"), None);
    }

    #[test]
    fn solves_a_known_low_difficulty_challenge() {
        let nonce = solve("abc", 1);
        let mut digest = Sha256::new();
        digest.update(b"abc:");
        digest.update(nonce.to_string().as_bytes());
        let hash = digest.finalize();
        let leading = u64::from_be_bytes([
            *hash.first().unwrap(),
            *hash.get(1).unwrap(),
            *hash.get(2).unwrap(),
            *hash.get(3).unwrap(),
            *hash.get(4).unwrap(),
            *hash.get(5).unwrap(),
            *hash.get(6).unwrap(),
            *hash.get(7).unwrap(),
        ])
        .leading_zeros();
        assert!(leading >= 1);
    }

    #[test]
    fn uppercases_only_the_first_character() {
        assert_eq!(upper_first("manhwa".to_owned()), "Manhwa");
        assert_eq!(upper_first(String::new()), "");
    }
}
