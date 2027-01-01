#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://kumaraw.com";
const SOURCE_ID: i64 = 6_580_524_146_378_639_197;
const TOKYO_OFFSET_SECS: i32 = 9 * 3600;

pub struct Kumaraw {
    info: SourceInfo,
    net: Net,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn el_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split([' ', '\t', '\n', '\r', '\x0c'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> Option<String> {
    let raw = element.attr(attr)?.trim();
    if raw.is_empty() {
        return None;
    }
    base.join(raw).ok().map(String::from)
}

fn without_domain(raw: &str) -> String {
    Url::parse(raw).map_or_else(
        |_| raw.to_owned(),
        |url| {
            let mut out = url.path().to_owned();
            if let Some(query) = url.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = url.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

fn parse_date_tokyo(text: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%-d-%-m-%Y") else {
        return 0;
    };
    let Some(naive) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(TOKYO_OFFSET_SECS) else {
        return 0;
    };
    offset
        .from_local_datetime(&naive)
        .earliest()
        .map_or(0, |dt| dt.timestamp_millis())
}

fn rating_stars(rating: f64, max: usize) -> String {
    let clamped = rating.clamp(0.0, f64::from(u16::try_from(max).unwrap_or(5)));
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Preserve the upstream numeric rounding and conversion rules"
    )]
    let halves = (clamped * 2.0).round() as usize;
    let full = (halves / 2).min(max);
    let half = usize::from(halves % 2 == 1 && full < max);
    let empty = max.saturating_sub(full + half);
    let mut out = String::with_capacity(max * 3);
    for _ in 0..full {
        out.push('★');
    }
    for _ in 0..half {
        out.push('✬');
    }
    for _ in 0..empty {
        out.push('☆');
    }
    out
}

fn rating_string(rate: &str, rate_count: i32) -> String {
    let rating_value = rate.parse::<f64>().unwrap_or(0.0);
    if rating_value <= 0.0 {
        return String::new();
    }
    let mut out = format!("{} {rate}", rating_stars(rating_value, 5));
    if rate_count > 0 {
        let _formatted = write!(out, " ({rate_count})");
    }
    out
}

fn search_manga_from_element(element: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link_sel = selector(".mg_name a")?;
    let img_sel = selector("img")?;
    let link = element
        .select(&link_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
    let url = abs_url(base, link, "href").map_or_default(|href| without_domain(&href));
    let title = el_text(link);
    let thumbnail_url = element
        .select(&img_sel)
        .next()
        .and_then(|img| abs_url(base, img, "src"))
        .and_then(|src| Url::parse(&src).ok())
        .map(|mut parsed| {
            parsed.set_query(None);
            String::from(parsed)
        });
    Ok(SManga {
        url,
        title: Some(title),
        thumbnail_url,
        ..SManga::default()
    })
}

fn find_info_value(document: &Html, label_needle: &str) -> Result<Option<String>, SourceError> {
    let item_sel = selector(".detail_listInfo > .item")?;
    let label_sel = selector(".info_label")?;
    let value_sel = selector(".info_value")?;
    for item in document.select(&item_sel) {
        let Some(label) = item.select(&label_sel).next() else {
            continue;
        };
        if el_text(label).contains(label_needle) {
            return Ok(item.select(&value_sel).next().map(el_text));
        }
    }
    Ok(None)
}

fn append_line(out: &mut String, line: &str) {
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str(line);
}

fn parse_description(document: &Html, title: &str) -> Result<String, SourceError> {
    let rate1_sel = selector(".detail_rate p span:nth-child(1)")?;
    let rate2_sel = selector(".detail_rate p span:nth-child(2)")?;
    let sub_sel = selector(".detail_groupButton p > span")?;
    let review_sel = selector(".detail_reviewContent")?;

    let mut out = String::new();

    if let Some(rate_el) = document.select(&rate1_sel).next()
        && let Some(count_el) = document.select(&rate2_sel).next()
    {
        let rate_text = el_text(rate_el);
        let rate = rate_text.split('/').next().unwrap_or(&rate_text);
        let count = el_text(count_el).parse::<i32>().unwrap_or(0);
        let formatted = rating_string(rate, count);
        if !formatted.is_empty() {
            append_line(&mut out, &format!("評価：{formatted}"));
        }
    }

    if let Some(views) = find_info_value(document, "ビュー")?
        && !views.is_empty()
    {
        append_line(&mut out, &format!("ビュー：{views}"));
    }

    if let Some(subs) = document.select(&sub_sel).next().map(el_text)
        && !subs.is_empty()
        && subs != "0"
    {
        append_line(&mut out, &format!("購読者数：{subs}"));
    }

    if let Some(magazine) = find_info_value(document, "雑誌")?
        && !magazine.is_empty()
        && magazine != "-"
    {
        append_line(&mut out, &format!("雑誌：{magazine}"));
    }

    if let Some(summary) = document.select(&review_sel).next().map(el_text)
        && !summary.is_empty()
        && summary != "Updating"
    {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&summary);
    }

    if let Some(raw_alts) = find_info_value(document, "ほかの名前")?
        && !raw_alts.is_empty()
    {
        let mut seen = HashSet::new();
        let alts: Vec<String> = raw_alts
            .split(',')
            .map(str::trim)
            .filter(|alt| seen.insert(*alt))
            .filter(|alt| *alt != title && *alt != "Updating")
            .map(|alt| format!("- {alt}"))
            .collect();
        if !alts.is_empty() {
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            out.push_str("ほかの名前：\n");
            out.push_str(&alts.join("\n"));
        }
    }

    Ok(out)
}

fn parse_details(document: &Html, base: &Url) -> Result<SManga, SourceError> {
    let h1_sel = selector("h1")?;
    let genre_sel = selector(".detail_listInfo a[href*='/genres/']")?;
    let avatar_sel = selector(".detail_avatar img")?;

    let title = document
        .select(&h1_sel)
        .next()
        .map(el_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let author = find_info_value(document, "著者")?.filter(|value| value != "Updating");
    let genre = document
        .select(&genre_sel)
        .map(el_text)
        .collect::<Vec<_>>()
        .join(", ");
    let thumbnail_url = document
        .select(&avatar_sel)
        .next()
        .and_then(|img| abs_url(base, img, "src"));
    let description = parse_description(document, &title)?;

    Ok(SManga {
        url: without_domain(base.as_str()),
        title: Some(title),
        thumbnail_url,
        author,
        description: Some(description),
        genre: Some(genre),
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapters(document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = selector("div.chapter_box div.item")?;
    let link_sel = selector("a.chapter_num")?;
    let date_sel = selector("p.chapter_info:nth-of-type(2)")?;

    let mut chapters = Vec::new();
    for item in document.select(&item_sel) {
        let link = item
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        let url = abs_url(base, link, "href").map_or_default(|href| without_domain(&href));
        let raw_name = el_text(link);
        let name = raw_name
            .strip_prefix('#')
            .unwrap_or(&raw_name)
            .trim_start()
            .to_owned();
        let date_upload = item
            .select(&date_sel)
            .next()
            .map_or(0, |el| parse_date_tokyo(&el_text(el)));
        chapters.push(SChapter {
            url,
            name,
            chapter_number: -1.0,
            scanlator: None,
            date_upload,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn strip_trailing_comma(json_str: &str) -> String {
    let trimmed = json_str.trim();
    if let Some(before_bracket) = trimmed.strip_suffix(']') {
        let inner = before_bracket.trim_end();
        if let Some(without_comma) = inner.strip_suffix(',') {
            return format!("{without_comma}]");
        }
    }
    trimmed.to_owned()
}

fn parse_page_list(html: &str) -> Result<Vec<Page>, SourceError> {
    let document = Html::parse_document(html);
    let script_sel = selector("script")?;
    let script = document
        .select(&script_sel)
        .map(|el| el.text().collect::<String>())
        .find(|data| data.contains("slides_p_path"))
        .ok_or_else(|| {
            SourceError::Other("スクリプトからの画像URL抽出に失敗しました".to_owned())
        })?;

    let raw_array = script
        .split_once("slides_p_path")
        .and_then(|(_, rest)| rest.split_once('='))
        .map(|(_, rest)| rest.split(';').next().unwrap_or(rest))
        .ok_or_else(|| SourceError::Other("missing slides_p_path array".to_owned()))?;

    let cleaned = strip_trailing_comma(raw_array);
    let encoded: Vec<String> = serde_json::from_str(&cleaned)
        .map_err(|error| SourceError::Other(format!("invalid slides_p_path json: {error}")))?;

    let mut pages = Vec::with_capacity(encoded.len());
    for (index, item) in encoded.into_iter().enumerate() {
        let compact: String = item.chars().filter(|ch| !ch.is_whitespace()).collect();
        let bytes = STANDARD
            .decode(compact.as_bytes())
            .map_err(|error| SourceError::Other(format!("invalid base64 image url: {error}")))?;
        let image_url = String::from_utf8(bytes)
            .map_err(|error| SourceError::Other(format!("invalid utf8 image url: {error}")))?;
        pages.push(Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(image_url),
            music_key: None,
        });
    }
    Ok(pages)
}

impl Kumaraw {
    #[must_use]
    pub fn new(lang: &str, net: Net, _clock: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Kumaraw".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Kumaraw ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url_for(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url_for(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn fetch_html(&self, url: &str) -> Result<(String, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?;
        let final_url = Url::parse(&response.url)
            .or_else(|_| Url::parse(url))
            .map_err(|error| SourceError::Other(format!("invalid response url: {error}")))?;
        let body = String::from_utf8_lossy(&response.body).into_owned();
        Ok((body, final_url))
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
impl Source for Kumaraw {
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
        let (html, final_url) = self.fetch_html(&format!("{BASE_URL}/")).await?;
        let document = Html::parse_document(&html);
        let day_sel = selector("div#top_day div.story_item")?;
        let month_sel = selector("div#top_month div.story_item")?;
        let all_sel = selector("div#top_all div.story_item")?;

        let mut seen = HashSet::new();
        let mut mangas = Vec::new();
        for element in document
            .select(&day_sel)
            .chain(document.select(&month_sel))
            .chain(document.select(&all_sel))
        {
            let manga = search_manga_from_element(element, &final_url)?;
            if seen.insert(manga.url.clone()) {
                mangas.push(manga);
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = if page > 1 {
            format!("{BASE_URL}/latest/{page}")
        } else {
            format!("{BASE_URL}/")
        };
        let (html, final_url) = self.fetch_html(&url).await?;
        let document = Html::parse_document(&html);
        let item_sel = selector("div.recoment_box div.story_item")?;
        let next_sel = selector(".pagination a[rel=next]")?;

        let mut mangas = Vec::new();
        for element in document.select(&item_sel) {
            mangas.push(search_manga_from_element(element, &final_url)?);
        }
        let has_next_page = document.select(&next_sel).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/mangas"))
            .map_err(|error| SourceError::Other(format!("invalid search url: {error}")))?;
        url.query_pairs_mut().append_pair("search", query);
        let (html, final_url) = self.fetch_html(url.as_str()).await?;
        let document = Html::parse_document(&html);
        let item_sel = selector("div.recoment_box div.story_item")?;

        let mut mangas = Vec::new();
        for element in document.select(&item_sel) {
            mangas.push(search_manga_from_element(element, &final_url)?);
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
        let url = Self::manga_url_for(&manga);
        let (html, final_url) = self.fetch_html(&url).await?;
        let document = Html::parse_document(&html);
        let details = parse_details(&document, &final_url)?;
        let chapters = parse_chapters(&document, &final_url)?;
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
        let manga_url = manga.map(Self::manga_url_for);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url_for(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = Self::chapter_url_for(chapter);
        let (html, _) = self.fetch_html(&url).await?;
        parse_page_list(&html)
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
