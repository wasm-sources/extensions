mod date;
mod html;
mod markdown;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use scraper::{ElementRef, Html};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::parse_relative_date;
use crate::html::{
    abs_url, doc_base_url, host_matches, jsoup_text, next_element_sibling, own_text,
    parse_selector, without_domain,
};
use crate::markdown::render;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 7_564_037_529_443_123_547;
const BASE_URL: &str = "https://lorangeteam.art";
const PREF_BASE_URL: &str = "overrideBaseUrl";
const PREF_TITLE: &str = "Tên miền tự chọn";
const PREF_DIALOG: &str = "Bỏ trống để sử dụng giá trị mặc định";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const TYPE_OPTIONS: &[(&str, &str)] = &[("Manhwa", "manhwa"), ("Manga", "manga")];
const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Ongoing", "ongoing"),
    ("Hoàn thành", "completed"),
    ("Hiatus", "hiatus"),
];

pub struct LorangeTeam {
    info: SourceInfo,
    net: Net,
    now: Clock,
    base_url: Mutex<String>,
    genres: Mutex<Option<Vec<(String, String)>>>,
}

struct ActiveFilter {
    param: &'static str,
    name: &'static str,
    options: Vec<(String, String)>,
}

impl LorangeTeam {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        let display_name = format!("L'orange Team ({})", lang.to_uppercase());
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "L'orange Team".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name,
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            base_url: Mutex::new(BASE_URL.to_owned()),
            genres: Mutex::new(None),
        }
    }

    fn current_base_url(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| BASE_URL.to_owned(), |guard| guard.clone())
    }

    async fn get(&self, url: String) -> Result<Response, SourceError> {
        let referer = format!("{}/", self.current_base_url());
        self.net
            .send(Request::get(url).header("Referer", referer))
            .await
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.get(url).await?.success()?;
        let body = response.text();
        let doc = Html::parse_document(&body);
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    fn cached_genres(&self) -> Option<Vec<(String, String)>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_genres(&self) -> Option<Vec<(String, String)>> {
        if let Some(cached) = self.cached_genres() {
            return Some(cached);
        }
        let response = self
            .get(format!("{}/truyen", self.current_base_url()))
            .await
            .ok()?
            .success()
            .ok()?;
        let doc = Html::parse_document(&response.text());
        let genres = parse_genres(&doc).ok()?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres.clone());
        }
        Some(genres)
    }

    fn preference_list(&self) -> Vec<Preference> {
        let current = self.current_base_url();
        vec![Preference::EditTextPreference {
            key: Some(PREF_BASE_URL.to_owned()),
            title: Some(PREF_TITLE.to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(BASE_URL.to_owned()),
            dialog_title: Some(PREF_TITLE.to_owned()),
            dialog_message: Some(PREF_DIALOG.to_owned()),
            text: None,
        }]
    }

    async fn get_manga_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let card_selector = parse_selector("a.manga-card")?;
        let next_selector = parse_selector("a[rel=next]")?;
        let site = self.current_base_url();
        let mut mangas = Vec::new();
        for card in doc.select(&card_selector) {
            if let Some(manga) = card_to_manga(card, &base, &site)? {
                mangas.push(manga);
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_selector).next().is_some(),
        })
    }

    async fn mangas_by_url(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        let segments = url_segments(url);
        let is_list = segments.as_slice() == ["truyen"]
            || (segments.len() == 2
                && *segments.first().ok_or(SourceError::NotFound)? == "the-loai");
        if !host_matches(url, &self.current_base_url()) || !is_list {
            return Ok(MangasPage {
                mangas: self.manga_by_url(url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        let path = segments.join("/");
        let mut params: Vec<(String, String)> = url
            .query_pairs()
            .filter(|(key, _)| key != "page")
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect();
        params.push(("page".to_owned(), page.to_string()));
        let list_url = with_query(&format!("{}/{path}", self.current_base_url()), &params);
        self.get_manga_list(list_url).await
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let segments = url_segments(url);
        if !host_matches(url, &self.current_base_url())
            || segments.len() < 2
            || *segments.first().ok_or(SourceError::NotFound)? != "truyen"
        {
            return Ok(None);
        }
        let path = format!("/truyen/{}", *segments.get(1).ok_or(SourceError::NotFound)?);
        let site = self.current_base_url();
        let (doc, base) = self.get_doc(format!("{site}{path}")).await?;
        Ok(Some(parse_details(&doc, &base, &path)?))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url.to_owned()).await?.success()?.into_fetched())
    }
}

#[async_trait]
impl Source for LorangeTeam {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if self.cached_genres().is_none() {
            let _ = self.load_genres().await;
            return Ok(vec![
                select_filter("Loại truyện", &pairs(TYPE_OPTIONS)),
                select_filter("Trạng thái", &pairs(STATUS_OPTIONS)),
                Filter::Separator {
                    name: String::new(),
                },
                Filter::Header {
                    name: FILTER_HINT.to_owned(),
                },
            ]);
        }
        let active = active_filters(self.cached_genres().as_deref());
        Ok(active
            .iter()
            .map(|filter| select_filter(filter.name, &filter.options))
            .collect())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preference_list())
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
            let trimmed = text.trim();
            if trimmed.is_empty() {
                BASE_URL.clone_into(&mut guard);
            } else if let Ok(parsed) = Url::parse(trimmed)
                && matches!(parsed.scheme(), "http" | "https")
            {
                *guard = parsed.origin().ascii_serialization();
            }
        }
        Ok(self.preference_list())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = with_query(
            &format!("{}/truyen", self.current_base_url()),
            &[("page".to_owned(), page.to_string())],
        );
        self.get_manga_list(url).await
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
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return self.mangas_by_url(&url, page).await;
        }
        let genres = self.load_genres().await;
        let active = active_filters(genres.as_deref());
        let mut params: Vec<(String, String)> = Vec::new();
        if !query.trim().is_empty() {
            params.push(("search".to_owned(), query.trim().to_owned()));
        }
        for (index, filter) in active.iter().enumerate() {
            let position = i32::try_from(index).unwrap_or(i32::MAX);
            if let Some(value) = selected_value(filters, position, &filter.options) {
                params.push((filter.param.to_owned(), value));
            }
        }
        params.push(("page".to_owned(), page.to_string()));
        let url = with_query(&format!("{}/truyen", self.current_base_url()), &params);
        self.get_manga_list(url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let site = self.current_base_url();
        let (doc, base) = self.get_doc(format!("{site}{}", manga.url)).await?;
        let details = parse_details(&doc, &base, &manga.url)?;
        let chapters = parse_chapters(&doc, &base, &site, (self.now)())?;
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
        let site = self.current_base_url();
        let manga_url = manga.map(|manga| format!("{site}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{site}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let site = self.current_base_url();
        let (doc, base) = self.get_doc(format!("{site}{}", chapter.url)).await?;
        let selector = parse_selector("main img[alt^=Page]")?;
        Ok(doc
            .select(&selector)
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
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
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
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn url_segments(url: &Url) -> Vec<&str> {
    url.path_segments()
        .map_or_default(|segments| segments.filter(|segment| !segment.is_empty()).collect())
}

fn pairs(options: &[(&str, &str)]) -> Vec<(String, String)> {
    options
        .iter()
        .map(|(label, value)| ((*label).to_owned(), (*value).to_owned()))
        .collect()
}

fn select_filter(name: &str, options: &[(String, String)]) -> Filter {
    let mut values = vec!["Tất cả".to_owned()];
    values.extend(options.iter().map(|(label, _)| label.clone()));
    Filter::Select {
        name: name.to_owned(),
        values,
        default: 0,
    }
}

fn active_filters(genres: Option<&[(String, String)]>) -> Vec<ActiveFilter> {
    let mut filters = Vec::new();
    if let Some(genres) = genres {
        filters.push(ActiveFilter {
            param: "genre",
            name: "Thể loại",
            options: genres.to_vec(),
        });
    }
    filters.push(ActiveFilter {
        param: "type",
        name: "Loại truyện",
        options: pairs(TYPE_OPTIONS),
    });
    filters.push(ActiveFilter {
        param: "status",
        name: "Trạng thái",
        options: pairs(STATUS_OPTIONS),
    });
    filters
}

fn selected_value(
    changes: &[FilterChange],
    position: i32,
    options: &[(String, String)],
) -> Option<String> {
    let state = changes
        .iter()
        .find(|change| change.position == position)?
        .select_state?;
    let index = usize::try_from(state).ok()?.checked_sub(1)?;
    options.get(index).map(|(_, value)| value.clone())
}

fn with_query(base: &str, params: &[(String, String)]) -> String {
    let mut url = base.to_owned();
    for (index, (key, value)) in params.iter().enumerate() {
        url.push(if index == 0 { '?' } else { '&' });
        url.push_str(&encode_query(key));
        url.push('=');
        url.push_str(&encode_query(value));
    }
    url
}

fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn parse_genres(doc: &Html) -> Result<Vec<(String, String)>, SourceError> {
    let selector = parse_selector("select[name=genre] option")?;
    let mut genres = Vec::new();
    for option in doc.select(&selector) {
        let Some(slug) = option
            .attr("value")
            .map(str::trim)
            .filter(|slug| !slug.is_empty() && *slug != "novel")
        else {
            continue;
        };
        let name = jsoup_text(option);
        if name.is_empty() {
            continue;
        }
        genres.push((name, slug.to_owned()));
    }
    Ok(genres)
}

fn card_to_manga(
    card: ElementRef<'_>,
    base: &Url,
    site: &str,
) -> Result<Option<SManga>, SourceError> {
    let kind_selector = parse_selector("h3 + p")?;
    if let Some(kind) = card.select(&kind_selector).next()
        && jsoup_text(kind) == "novel"
    {
        return Ok(None);
    }
    let title_selector = parse_selector("h3")?;
    let title = card
        .select(&title_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let image_selector = parse_selector("img")?;
    let thumbnail_url = card
        .select(&image_selector)
        .next()
        .map(|img| abs_url(base, img, "src"));
    Ok(Some(SManga {
        url: without_domain(&abs_url(base, card, "href"), site),
        title: Some(jsoup_text(title)),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }))
}

fn parse_details(doc: &Html, base: &Url, manga_url: &str) -> Result<SManga, SourceError> {
    let title_selector = parse_selector("main h1")?;
    let title = doc
        .select(&title_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let image_selector = parse_selector("main img")?;
    let thumbnail_url = doc
        .select(&image_selector)
        .next()
        .map(|img| abs_url(base, img, "src"));
    let genres = parse_genres_vec(doc)?;

    let content_rating = genres
        .iter()
        .any(|g| matches!(g.as_str(), "Adult" | "Smut" | "18+" | "19+" | "Hentai"))
        .then_some(ext_common::api::ContentRating::Adults);
    let original_language = info_value(doc, "Loại truyện")?
        .as_deref()
        .and_then(ext_common::metadata::comic_type_language)
        .map(str::to_owned);
    let views = info_value(doc, "Lượt xem")?
        .as_deref()
        .and_then(parse_count);
    let rating = info_value(doc, "Đánh giá")?.and_then(|text| parse_rating(&text));
    let extra_info = info_value(doc, "Xuất bản")?
        .filter(|value| value != "N/A")
        .map(|value| ext_common::api::ExtraInfo {
            label: "Xuất bản".to_owned(),
            value,
        })
        .into_iter()
        .collect();
    Ok(SManga {
        url: manga_url.to_owned(),
        title: Some(jsoup_text(title)),
        artist: None,
        author: None,
        description: parse_description(doc, base)?,
        genres,
        original_language,
        content_rating,
        stats: ext_common::api::MangaStats {
            views,
            ..Default::default()
        },
        rating,
        extra_info,
        status: parse_status(doc)?,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn parse_genres_vec(doc: &Html) -> Result<Vec<String>, SourceError> {
    let span_selector = parse_selector("span")?;
    let pill_selector = parse_selector("a.tag-pill")?;
    let mut genres: Vec<String> = Vec::new();
    for span in doc.select(&span_selector) {
        if !own_text(span).to_lowercase().contains("thể loại") {
            continue;
        }
        let Some(container) = next_element_sibling(span) else {
            continue;
        };
        for pill in container.select(&pill_selector) {
            let name = jsoup_text(pill);
            if !name.is_empty() && !genres.contains(&name) {
                genres.push(name);
            }
        }
    }
    Ok(genres)
}

fn info_value(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let needle = format!("{label}:");
    let selector = parse_selector("main span.font-semibold")?;
    for span in doc.select(&selector) {
        if jsoup_text(span) != needle {
            continue;
        }
        if let Some(parent) = span.parent().and_then(ElementRef::wrap) {
            let full = jsoup_text(parent);
            let value = full.strip_prefix(&needle).unwrap_or(&full).trim();
            if !value.is_empty() {
                return Ok(Some(value.to_owned()));
            }
        }
    }
    Ok(None)
}

fn parse_count(text: &str) -> Option<i64> {
    let cleaned = text.trim().replace(',', "");
    if cleaned.is_empty() {
        return None;
    }
    let (num_part, multiplier) = match cleaned.chars().last()? {
        'k' | 'K' => (&cleaned[..cleaned.len() - 1], 1_000.0),
        'm' | 'M' => (&cleaned[..cleaned.len() - 1], 1_000_000.0),
        'b' | 'B' => (&cleaned[..cleaned.len() - 1], 1_000_000_000.0),
        _ => (cleaned.as_str(), 1.0),
    };
    let parsed = num_part.trim().parse::<f64>().ok()?;
    if !parsed.is_finite() {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "counts fit in i64"
    )]
    Some((parsed * multiplier).round() as i64)
}

fn parse_rating(text: &str) -> Option<ext_common::api::MangaRating> {
    let (score_part, rest) = text.split_once('(')?;
    let score = score_part
        .trim()
        .replace(',', ".")
        .parse::<f64>()
        .ok()
        .filter(|value| *value > 0.0)?;
    let votes_str = rest.split("bình chọn").next()?.trim();
    let votes = parse_count(votes_str).filter(|count| *count > 0)?;
    ext_common::metadata::rating_from_scale(score, 5.0, i32::try_from(votes).ok())
}

fn parse_chapter_number(name: &str) -> Option<String> {
    let lower = name.to_lowercase();
    for prefix in ["chapter", "chương", "chuong", "chap"] {
        if let Some(pos) = lower.find(prefix) {
            let after = name[pos + prefix.len()..].trim_start();
            let num: String = after
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            if let Ok(parsed) = num.parse::<f64>() {
                return Some(ext_common::metadata::chapter_number_string(parsed));
            }
        }
    }
    None
}

fn parse_status(doc: &Html) -> Result<i32, SourceError> {
    let span_selector = parse_selector("span")?;
    let Some(span) = doc
        .select(&span_selector)
        .find(|span| own_text(*span).to_lowercase().contains("trạng thái"))
    else {
        return Ok(0);
    };
    let value = next_element_sibling(span).map_or_default(jsoup_text);
    Ok(match value.to_lowercase().as_str() {
        "ongoing" => 1,
        "completed" => 2,
        "hiatus" => 6,
        _ => 0,
    })
}

fn parse_description(doc: &Html, base: &Url) -> Result<Option<String>, SourceError> {
    let section_selector = parse_selector("section")?;
    let heading_selector = parse_selector("h2")?;
    let Some(section) = doc.select(&section_selector).find(|section| {
        section
            .select(&heading_selector)
            .any(|heading| jsoup_text(heading).to_lowercase().contains("nội dung"))
    }) else {
        return Ok(None);
    };
    let Some(paragraph) = section
        .children()
        .filter_map(ElementRef::wrap)
        .find(|child| child.value().name() == "p")
    else {
        return Ok(None);
    };
    Ok(Some(render(paragraph, base)).filter(|text| !text.is_empty()))
}

fn parse_chapters(
    doc: &Html,
    base: &Url,
    site: &str,
    now_ms: i64,
) -> Result<Vec<SChapter>, SourceError> {
    let section_selector = parse_selector("section")?;
    let heading_selector = parse_selector("h2")?;
    let link_selector = parse_selector(r#"a[href*="/chuong/"]"#)?;
    let name_selector = parse_selector("span.font-semibold")?;
    let date_selector = parse_selector("span.text-xs")?;
    let Some(section) = doc.select(&section_selector).find(|section| {
        section.select(&heading_selector).any(|heading| {
            jsoup_text(heading)
                .to_lowercase()
                .contains("danh sách chương")
        })
    }) else {
        return Ok(Vec::new());
    };
    let mut chapters = Vec::new();
    for link in section.select(&link_selector) {
        let name = link
            .select(&name_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
        let date = link.select(&date_selector).next().map(jsoup_text);
        let chapter_name = jsoup_text(name);
        let number = parse_chapter_number(&chapter_name);
        chapters.push(SChapter {
            url: without_domain(&abs_url(base, link, "href"), site),
            name: chapter_name,
            date_upload: parse_relative_date(date.as_deref(), now_ms),
            chapter_number: number
                .as_deref()
                .and_then(|v| v.parse().ok())
                .unwrap_or(-1.0),
            number,
            scanlator: None,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn select(select_state: i32) -> FilterChange {
        FilterChange {
            position: 0,
            select_state: Some(select_state),
            ..FilterChange::default()
        }
    }

    #[test]
    fn genre_positions_follow_the_loaded_filter_list() {
        let genres = vec![
            ("Boy Love".to_owned(), "boy-love".to_owned()),
            (
                "Công bán manh (meo meo)".to_owned(),
                "cong-ban-manh-meo-meo".to_owned(),
            ),
        ];
        let active = active_filters(Some(&genres));
        assert_eq!(active.first().unwrap().param, "genre");
        assert_eq!(
            selected_value(&[select(1)], 0, &active.first().unwrap().options).as_deref(),
            Some("boy-love")
        );
        assert_eq!(
            selected_value(&[select(2)], 0, &active.first().unwrap().options).as_deref(),
            Some("cong-ban-manh-meo-meo")
        );
        assert_eq!(
            selected_value(&[select(0)], 0, &active.first().unwrap().options),
            None
        );
        assert_eq!(active.get(1).unwrap().param, "type");
        assert_eq!(active.get(2).unwrap().param, "status");
    }

    #[test]
    fn without_genres_the_selects_shift_up() {
        let active = active_filters(None);
        assert_eq!(active.first().unwrap().param, "type");
        assert_eq!(active.get(1).unwrap().param, "status");
        assert_eq!(
            selected_value(&[select(2)], 0, &active.first().unwrap().options).as_deref(),
            Some("manga")
        );
    }

    #[test]
    fn query_values_are_encoded_like_the_http_builder() {
        assert_eq!(
            with_query(
                "https://lorangeteam.art/truyen",
                &[
                    ("search".to_owned(), "hello world".to_owned()),
                    ("page".to_owned(), "2".to_owned()),
                ],
            ),
            "https://lorangeteam.art/truyen?search=hello%20world&page=2"
        );
        assert_eq!(
            with_query(
                "https://mangaball.net/x",
                &[("chapterLanguage".to_owned(), "zh,zh-cn".to_owned())],
            ),
            "https://mangaball.net/x?chapterLanguage=zh%2Czh-cn"
        );
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
