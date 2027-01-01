#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{NaiveDate, TimeZone};
use chrono_tz::America::Los_Angeles;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use percent_encoding::percent_decode_str;
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.thedrawplay.com";
const SOURCE_ID: i64 = 4_143_405_086_510_283_343;
const SHOW_NOTES_KEY: &str = "showAuthorsNotes";
const NOTES_PAGE_LENGTH: usize = 3000;
const TEXT_INTERCEPTOR_HOST: &str = "tachiyomi-lib-textinterceptor";

pub struct Thedrawplay {
    info: SourceInfo,
    net: Net,
    show_notes: Mutex<bool>,
}

impl Thedrawplay {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "The Draw Play".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("The Draw Play ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            show_notes: Mutex::new(false),
        }
    }

    fn shows_notes(&self) -> bool {
        self.show_notes.lock().is_ok_and(|guard| *guard)
    }

    fn preferences_list(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(SHOW_NOTES_KEY.to_owned()),
            title: Some("Show author's notes".to_owned()),
            summary: Some("Adds the text posted with each strip as pages".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.shows_notes()),
            default: false,
        }]
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((Html::parse_document(&response.text()), base))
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

fn comic() -> SManga {
    SManga {
        url: "/archive/".to_owned(),
        title: Some("The Draw Play".to_owned()),
        author: Some("Dave Rappoccio".to_owned()),
        artist: Some("Dave Rappoccio".to_owned()),
        description: Some(
            "The Draw Play is a labor of love by a football fan who needs something to do during the offseason. \
             It exists as an outlet to make fun of and comment on the current state of the NFL and occasionally other things."
                .to_owned(),
        ),
        status: 1,
        thumbnail_url: Some(format!(
            "{BASE_URL}/wp-content/uploads/2025/09/cropped-SiteLogo.png"
        )),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        ..SManga::default()
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = decode(parsed.path());
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(&decode(query));
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(&decode(fragment));
            }
            out
        },
    )
}

fn decode(input: &str) -> String {
    percent_decode_str(input).decode_utf8_lossy().into_owned()
}

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(text) = raw else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%b %d %Y") else {
        return 0;
    };
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Los_Angeles
        .from_local_datetime(&midnight)
        .earliest()
        .map_or(0, |value| value.timestamp_millis())
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let rows = selector("h3.year-title, tr")?;
    let title_cell = selector("td.archive-title")?;
    let link = selector("td.archive-title > a")?;
    let date_cell = selector("td.archive-date")?;
    let mut year = String::new();
    let mut chapters = Vec::new();
    for element in doc.select(&rows) {
        if element.value().name() == "h3" {
            year = jsoup_text(element);
            continue;
        }
        if element.select(&title_cell).next().is_none() {
            continue;
        }
        let anchor = element
            .select(&link)
            .next()
            .ok_or_else(|| SourceError::Other("missing archive link".to_owned()))?;
        let date = element
            .select(&date_cell)
            .next()
            .map(|cell| format!("{} {year}", jsoup_text(cell)));
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, anchor, "href")),
            name: jsoup_text(anchor),
            date_upload: parse_date(date.as_deref()),
            ..SChapter::default()
        });
    }
    chapters.reverse();
    Ok(chapters)
}

fn kotlin_lines(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        match byte {
            b'\r' => {
                lines.push(&text[start..index]);
                if bytes.get(index + 1) == Some(&b'\n') {
                    index += 1;
                }
                start = index + 1;
            }
            b'\n' => {
                lines.push(&text[start..index]);
                start = index + 1;
            }
            _ => {}
        }
        index += 1;
    }
    lines.push(&text[start..]);
    lines
}

fn escape_html(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        match ch {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&#34;"),
            ' '..='~' => out.push(ch),
            other => {
                out.push_str("&#");
                out.push_str(&u32::from(other).to_string());
                out.push(';');
            }
        }
    }
    out
}

fn uri_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        let ch = char::from(byte);
        if ch.is_ascii_alphanumeric() || "-_.!~*'()".contains(ch) {
            out.push(ch);
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn text_page(title: &str, text: &str) -> String {
    format!(
        "http://{TEXT_INTERCEPTOR_HOST}/{}/{}",
        uri_encode(title),
        uri_encode(text)
    )
}

fn caption_page(caption: &str) -> String {
    let escaped = kotlin_lines(caption)
        .iter()
        .map(|line| escape_html(line))
        .collect::<Vec<_>>()
        .join("<br>");
    text_page("", &escaped)
}

const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

fn push_escaped_text(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            other => out.push(other),
        }
    }
}

fn push_escaped_attr(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            other => out.push(other),
        }
    }
}

fn push_outer_html(out: &mut String, element: ElementRef<'_>) {
    if element.value().name() == "img" {
        return;
    }
    let name = element.value().name();
    out.push('<');
    out.push_str(name);
    for (key, value) in element.value().attrs() {
        out.push(' ');
        out.push_str(key);
        out.push_str("=\"");
        push_escaped_attr(out, value);
        out.push('"');
    }
    out.push('>');
    if VOID_ELEMENTS.contains(&name) {
        return;
    }
    for child in element.children() {
        match child.value() {
            Node::Element(_) => {
                if let Some(child) = ElementRef::wrap(child) {
                    push_outer_html(out, child);
                }
            }
            Node::Text(text) => push_escaped_text(out, &text.text),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    out.push_str("</");
    out.push_str(name);
    out.push('>');
}

#[async_trait]
impl Source for Thedrawplay {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences_list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(value) = value
            && let Ok(mut guard) = self.show_notes.lock()
        {
            *guard = value;
        }
        Ok(self.preferences_list())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: vec![comic()],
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
        let needle = query.to_lowercase();
        let mangas = vec![comic()]
            .into_iter()
            .filter(|manga| {
                [&manga.title, &manga.author, &manga.description]
                    .into_iter()
                    .flatten()
                    .any(|value| value.to_lowercase().contains(&needle))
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
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_chapters {
            let mut comic = comic();
            comic.initialized = true;
            return Ok(MangaUpdate {
                manga: comic,
                chapters,
                related: None,
            });
        }
        let (doc, base) = self.get_doc(Self::manga_url(&manga)).await?;
        let chapters = parse_chapters(&doc, &base)?;
        let mut comic = comic();
        comic.initialized = true;
        Ok(MangaUpdate {
            manga: comic,
            chapters,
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
        let (doc, base) = self.get_doc(Self::chapter_url(chapter)).await?;
        let show_notes = self.shows_notes();
        let title_sel = selector(".post-title")?;
        let post_title = doc.select(&title_sel).next().map(jsoup_text);
        let img_sel = selector("#comic img")?;
        let mut urls = Vec::new();
        for strip in doc.select(&img_sel) {
            urls.push(abs_url(&base, strip, "src"));
            let caption = strip
                .attr("title")
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned);
            if let Some(caption) = caption
                && post_title.as_deref() != Some(caption.as_str())
            {
                urls.push(caption_page(&caption));
            }
        }
        let entry_sel = selector(".post-content .entry")?;
        let mut notes = String::new();
        if let Some(entry) = doc.select(&entry_sel).next() {
            let images_sel = selector("img")?;
            for block in entry.children().filter_map(ElementRef::wrap) {
                let images: Vec<_> = block.select(&images_sel).collect();
                if !images.is_empty() {
                    flush_notes(&mut urls, &mut notes);
                    for image in images {
                        urls.push(abs_url(&base, image, "src"));
                    }
                }
                let text = jsoup_text(block);
                if show_notes && !text.is_empty() {
                    let mut html = String::new();
                    push_outer_html(&mut html, block);
                    notes.push_str(&html);
                    if notes.encode_utf16().count() > NOTES_PAGE_LENGTH {
                        flush_notes(&mut urls, &mut notes);
                    }
                }
            }
        }
        flush_notes(&mut urls, &mut notes);
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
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

fn flush_notes(urls: &mut Vec<String>, notes: &mut String) {
    if notes.is_empty() {
        return;
    }
    urls.push(text_page("", notes));
    notes.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_html_matches_android() {
        assert_eq!(
            escape_html(r#"a "b" & <c> 'd'"#),
            "a &#34;b&#34; &amp; &lt;c&gt; 'd'"
        );
        assert_eq!(escape_html("café"), "caf&#233;");
    }

    #[test]
    fn uri_encode_keeps_android_allowed_chars() {
        assert_eq!(uri_encode("who's name & more"), "who's%20name%20%26%20more");
        assert_eq!(uri_encode("café"), "caf%C3%A9");
        assert_eq!(uri_encode("a/b#c"), "a%2Fb%23c");
    }

    #[test]
    fn caption_page_escapes_then_encodes_lines() {
        assert_eq!(
            caption_page("one \"two\"\nthree & four"),
            "http://tachiyomi-lib-textinterceptor//one%20%26%2334%3Btwo%26%2334%3B%3Cbr%3Ethree%20%26amp%3B%20four"
        );
    }

    #[test]
    fn kotlin_lines_splits_all_line_endings() {
        assert_eq!(kotlin_lines("a\nb\r\nc\rd"), vec!["a", "b", "c", "d"]);
        assert_eq!(kotlin_lines("trailing\n"), vec!["trailing", ""]);
    }

    #[test]
    fn parse_date_uses_los_angeles_midnight() {
        assert_eq!(parse_date(Some("Dec 4 2026")), 1_796_371_200_000);
        assert_eq!(parse_date(Some("Mar 9 2026")), 1_773_039_600_000);
        assert_eq!(parse_date(Some("not a date")), 0);
        assert_eq!(parse_date(None), 0);
    }

    #[test]
    fn strip_domain_keeps_path_query_and_fragment() {
        assert_eq!(
            strip_domain("https://www.thedrawplay.com/comic/x/"),
            "/comic/x/"
        );
        assert_eq!(
            strip_domain("https://www.thedrawplay.com/a?b=1#c"),
            "/a?b=1#c"
        );
        assert_eq!(
            strip_domain("https://www.thedrawplay.com/comic/%e2%80%a2x/"),
            "/comic/•x/"
        );
    }
}
