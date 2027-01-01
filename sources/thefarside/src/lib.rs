#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{NaiveDate, TimeZone};
use chrono_tz::America::Chicago;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.thefarside.com";
const SOURCE_ID: i64 = 6_675_391_126_259_818_336;
const AUTHOR: &str = "Gary Larson";
const DAY_FORMAT: &str = "%A, %B %-d, %Y";
const POST_DATE_FORMAT: &str = "%B %-d, %Y";

pub struct TheFarSide {
    info: SourceInfo,
    net: Net,
}

impl TheFarSide {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "The Far Side".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("The Far Side ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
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

    async fn daily_doses(
        &self,
        name: String,
        previous: Option<String>,
    ) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = Vec::new();
        let mut next = Some((name, previous));
        while let Some((name, previous)) = next {
            let day = NaiveDate::parse_from_str(&name, DAY_FORMAT)
                .map_err(|error| SourceError::Other(format!("invalid day {name}: {error}")))?;
            chapters.push(SChapter {
                url: day_path(day),
                name,
                date_upload: start_of_day(day),
                chapter_number: chapter_number(day),
                ..SChapter::default()
            });
            next = match previous {
                Some(url) => {
                    let (document, _) = self.get_document(url).await?;
                    Some(daily_header(&document)?)
                }
                None => None,
            };
        }
        Ok(chapters)
    }

    async fn new_stuff(&self, lab: String) -> Result<Vec<SChapter>, SourceError> {
        let (document, _) = self.get_document(lab).await?;
        let slide_sel = parse_selector(".swiper-slide[data-path]")?;
        let date_sel = parse_selector(".tfs-comic-new__meta > span")?;
        let mut chapters: Vec<SChapter> = document
            .select(&slide_sel)
            .map(|slide| {
                let url = slide.attr("data-path").unwrap_or_default().to_owned();
                let name = url
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .split('-')
                    .map(|part| {
                        let mut chars = part.chars();
                        chars.next().map_or_else(String::new, |first| {
                            first.to_uppercase().collect::<String>() + chars.as_str()
                        })
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                SChapter {
                    url,
                    name,
                    date_upload: parse_post_date(
                        slide.select(&date_sel).next().map(own_text).as_deref(),
                    ),
                    ..SChapter::default()
                }
            })
            .collect();
        chapters.reverse();
        Ok(chapters)
    }

    async fn update_daily(&self, mut manga: SManga) -> Result<MangaUpdate, SourceError> {
        let (name, previous) = {
            let (document, base) = self
                .get_document(format!("{BASE_URL}{}", manga.url))
                .await?;
            fill_details(&mut manga, &document, &base)?;
            daily_header(&document)?
        };
        let chapters = self.daily_doses(name, previous).await?;
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn update_new_stuff(&self, mut manga: SManga) -> Result<MangaUpdate, SourceError> {
        let lab = {
            let (document, base) = self
                .get_document(format!("{BASE_URL}{}", manga.url))
                .await?;
            fill_details(&mut manga, &document, &base)?;
            new_stuff_lab(&document)?
        };
        let chapters = self.new_stuff(lab).await?;
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    fn sketchbook_chapters(document: &Html, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let selector = format!("a.tfs-page-preview__header[href^=\"{}/\"]", manga.url);
        let link_sel = parse_selector(&selector)?;
        let mut chapters: Vec<SChapter> = document
            .select(&link_sel)
            .map(|link| {
                let href = link.attr("href").unwrap_or_default().trim().to_owned();
                SChapter {
                    url: href,
                    name: jsoup_text(link),
                    ..SChapter::default()
                }
            })
            .collect();
        chapters.sort_by_key(|chapter| {
            std::cmp::Reverse(
                chapter
                    .url
                    .split('/')
                    .nth(2)
                    .and_then(|id| id.parse::<i64>().ok())
                    .unwrap_or(0),
            )
        });
        Ok(chapters)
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

fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(name) if name.name() == "br" => Some(" "),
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

fn fill_details(manga: &mut SManga, document: &Html, base: &Url) -> Result<(), SourceError> {
    let lead_sel = parse_selector("main p.lead")?;
    manga.description = document
        .select(&lead_sel)
        .next()
        .map(|lead| to_markdown(lead, base))
        .filter(|text| !text.is_empty());
    let thumbnail_sel = parse_selector("main img[data-src]")?;
    let meta_sel = parse_selector(r#"meta[property="og:image"]"#)?;
    manga.thumbnail_url = document
        .select(&thumbnail_sel)
        .next()
        .and_then(|image| image.attr("data-src"))
        .map(|src| absolute(base, src))
        .filter(|url| !url.is_empty())
        .or_else(|| {
            document
                .select(&meta_sel)
                .next()
                .and_then(|meta| meta.attr("content"))
                .map(str::trim)
                .filter(|content| !content.is_empty())
                .map(str::to_owned)
        });
    Ok(())
}

fn daily_header(document: &Html) -> Result<(String, Option<String>), SourceError> {
    let header_sel = parse_selector(".tfs-section-header h3")?;
    let link_sel = parse_selector("a.tfs-button")?;
    let name = document
        .select(&header_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing daily dose header".to_owned()))?;
    let previous = document
        .select(&link_sel)
        .find(|link| jsoup_text(*link).to_lowercase().contains("previous day"))
        .and_then(|link| link.attr("href"))
        .map(|href| format!("{BASE_URL}{}", href.trim()));
    Ok((name, previous))
}

fn new_stuff_lab(document: &Html) -> Result<String, SourceError> {
    let door_sel = parse_selector("a.tfs-new-stuff-letter__door")?;
    document
        .select(&door_sel)
        .next()
        .and_then(|door| door.attr("href"))
        .map(|href| format!("{BASE_URL}{}", href.trim()))
        .ok_or_else(|| SourceError::Other("missing new stuff door".to_owned()))
}

fn sections() -> Vec<SManga> {
    [
        ("/", "The Daily Dose"),
        ("/new-stuff", "New Stuff"),
        ("/comic-collections", "Comic Collections"),
        ("/sketchbooks", "Sketchbooks"),
    ]
    .into_iter()
    .map(|(url, title)| SManga {
        url: url.to_owned(),
        title: Some(title.to_owned()),
        author: Some(AUTHOR.to_owned()),
        artist: Some(AUTHOR.to_owned()),
        ..SManga::default()
    })
    .collect()
}

fn day_path(day: NaiveDate) -> String {
    format!("/{}", day.format("%Y/%m/%d"))
}

fn start_of_day(day: NaiveDate) -> i64 {
    day.and_hms_opt(0, 0, 0)
        .and_then(|naive| Chicago.from_local_datetime(&naive).single())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn chapter_number(day: NaiveDate) -> f32 {
    let epoch = NaiveDate::from_ymd_opt(1970, 1, 1).unwrap_or(day);
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "chapter numbers are small epoch-day based f32 values"
    )]
    let number = day.signed_duration_since(epoch).num_days() as f32 / 100_000.0;
    number
}

fn parse_post_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return 0;
    };
    NaiveDate::parse_from_str(raw, POST_DATE_FORMAT)
        .ok()
        .map_or(0, start_of_day)
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "canvas"
            | "dd"
            | "details"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "li"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "summary"
            | "table"
            | "tbody"
            | "td"
            | "tfoot"
            | "th"
            | "thead"
            | "tr"
            | "ul"
            | "video"
    )
}

fn to_markdown(element: ElementRef<'_>, base: &Url) -> String {
    let mut out = String::new();
    append_children(element, base, &mut out);
    normalize_markdown(&out)
}

fn append_children(element: ElementRef<'_>, base: &Url, out: &mut String) {
    for child in element.children() {
        match child.value() {
            Node::Text(text) => append_text(&text.text, out),
            Node::Element(_) => {
                if let Some(element) = ElementRef::wrap(child) {
                    append_element(element, base, out);
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

fn append_element(element: ElementRef<'_>, base: &Url, out: &mut String) {
    let name = element.value().name();
    match name {
        "br" => out.push('\n'),
        "b" | "strong" => append_emphasis(element, base, out, "**"),
        "i" | "em" => append_emphasis(element, base, out, "*"),
        "a" => append_link(element, base, out),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            out.push_str("\n\n");
            append_emphasis(element, base, out, "**");
            out.push_str("\n\n");
        }
        _ if is_block(name) => {
            out.push_str("\n\n");
            append_children(element, base, out);
            out.push_str("\n\n");
        }
        _ => append_children(element, base, out),
    }
}

fn append_emphasis(element: ElementRef<'_>, base: &Url, out: &mut String, marker: &str) {
    let mut content = String::new();
    append_children(element, base, &mut content);
    let text = content.trim();
    if text.is_empty() || text.contains('\n') {
        out.push_str(&content);
        return;
    }
    out.push_str(&content[..content.len() - content.trim_start().len()]);
    out.push_str(marker);
    out.push_str(text);
    out.push_str(marker);
    out.push_str(&content[content.trim_end().len()..]);
}

fn append_link(element: ElementRef<'_>, base: &Url, out: &mut String) {
    let mut content = String::new();
    append_children(element, base, &mut content);
    let text = content.trim();
    let href = element
        .attr("href")
        .and_then(|href| base.join(href.trim()).ok())
        .map_or_default(|url| url.to_string());
    if text.is_empty() || !href.starts_with("http") || text.contains('\n') {
        out.push_str(&content);
        return;
    }
    out.push('[');
    out.push_str(text);
    out.push_str("](");
    out.push_str(&href);
    out.push(')');
}

fn append_text(text: &str, out: &mut String) {
    if text.starts_with(' ') {
        out.push(' ');
    }
    out.push_str(&escape_markdown_inline(text.trim_matches(' ')));
    if text.len() > 1 && text.ends_with(' ') {
        out.push(' ');
    }
}

fn escape_markdown_inline(text: &str) -> String {
    text.chars()
        .fold(String::with_capacity(text.len()), |mut out, c| {
            if matches!(c, '\\' | '*' | '_' | '[' | ']' | '<') {
                out.push('\\');
            }
            out.push(c);
            out
        })
}

fn normalize_markdown(text: &str) -> String {
    let mut out = String::new();
    for (index, line) in text.split('\n').map(normalize_line).enumerate() {
        if index > 0 {
            out.push('\n');
        }
        if line.chars().all(char::is_whitespace) {
            continue;
        }
        out.push_str(&line);
    }
    let collapsed = collapse_newlines(&out);
    collapsed.trim().to_owned()
}

fn normalize_line(line: &str) -> String {
    let trimmed = line.trim_start_matches([' ', '\t']);
    if trimmed.starts_with("- ") || starts_with_ordered_marker(trimmed) {
        return collapse_spaces(trimmed).trim_end().to_owned();
    }
    collapse_spaces(trimmed).trim_end().to_owned()
}

fn starts_with_ordered_marker(line: &str) -> bool {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || digits > 9 {
        return false;
    }
    let rest = &line[digits..];
    (rest.starts_with('.') || rest.starts_with(')')) && rest[1..].starts_with(' ')
}

fn collapse_spaces(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut previous_was_space = false;
    for c in text.chars() {
        if c == ' ' || c == '\t' {
            if !previous_was_space {
                out.push(' ');
            }
            previous_was_space = true;
        } else {
            out.push(c);
            previous_was_space = false;
        }
    }
    out
}

fn collapse_newlines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut newlines = 0;
    for c in text.chars() {
        if c == '\n' {
            newlines += 1;
            if newlines <= 2 {
                out.push(c);
            }
        } else {
            newlines = 0;
            out.push(c);
        }
    }
    out
}

#[async_trait]
impl Source for TheFarSide {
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
            mangas: sections(),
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
        let mangas = sections()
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
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if fetch_chapters {
            if manga.url == "/" {
                return self.update_daily(manga).await;
            }
            if manga.url == "/new-stuff" {
                return self.update_new_stuff(manga).await;
            }
        }
        let (document, base) = self
            .get_document(format!("{BASE_URL}{}", manga.url))
            .await?;
        fill_details(&mut manga, &document, &base)?;
        let chapters = if fetch_chapters {
            Self::sketchbook_chapters(&document, &manga)?
        } else {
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
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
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
        let cartoons: Vec<ElementRef<'_>> = if chapter.url.starts_with("/new-stuff/") {
            let selector = format!(".swiper-slide[data-path=\"{}\"]", chapter.url);
            document.select(&parse_selector(&selector)?).collect()
        } else {
            document
                .select(&parse_selector(".js-comic, .tfs-post__sketch-image")?)
                .collect()
        };
        let image_sel = parse_selector("img[data-src]")?;
        let caption_sel = parse_selector("figcaption")?;
        Ok(cartoons
            .into_iter()
            .enumerate()
            .map(|(index, cartoon)| {
                let image = cartoon
                    .select(&image_sel)
                    .next()
                    .and_then(|image| image.attr("data-src"))
                    .map_or_default(|src| absolute(&base, src));
                let caption = cartoon
                    .select(&caption_sel)
                    .next()
                    .map(jsoup_text)
                    .filter(|text| !text.is_empty());
                let image_url =
                    caption.map_or_else(|| image.clone(), |caption| format!("{image}#{caption}"));
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                }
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
        let clean = url.split('#').next().unwrap_or(&url);
        let fetched = self.fetch_to_file(clean).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn absolute(base: &Url, value: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        return String::new();
    }
    if value.starts_with("http://") || value.starts_with("https://") {
        return value.to_owned();
    }
    base.join(value).map_or_default(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_paths_and_numbers_are_derived_from_the_date() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 6).unwrap();
        assert_eq!(day_path(day), "/2026/12/06");
        assert!((chapter_number(day) - 0.207_93).abs() < 0.000_01);
    }

    #[test]
    fn day_headers_are_parsed() {
        let day = NaiveDate::parse_from_str("Sunday, December 6, 2026", DAY_FORMAT).unwrap();
        assert_eq!(day_path(day), "/2026/12/06");
        assert_eq!(
            start_of_day(day),
            1_796_536_800_000,
            "Chicago midnight in epoch millis"
        );
        assert_eq!(
            parse_post_date(Some("December 4, 2026")),
            start_of_day(NaiveDate::from_ymd_opt(2026, 12, 4).unwrap())
        );
        assert_eq!(parse_post_date(None), 0);
    }

    #[test]
    fn lead_paragraphs_become_markdown() {
        let html = r#"<main><p class="lead">Selections of classic <em>The Far Side</em> comics, updated daily</p></main>"#;
        let doc = Html::parse_document(html);
        let lead = doc
            .select(&Selector::parse("main p.lead").unwrap())
            .next()
            .unwrap();
        let base = Url::parse(BASE_URL).unwrap();
        assert_eq!(
            to_markdown(lead, &base),
            "Selections of classic *The Far Side* comics, updated daily"
        );
    }

    #[test]
    fn sections_are_listed_in_order() {
        let titles: Vec<String> = sections()
            .into_iter()
            .map(|manga| manga.title.unwrap_or_default())
            .collect();
        assert_eq!(
            titles,
            [
                "The Daily Dose",
                "New Stuff",
                "Comic Collections",
                "Sketchbooks"
            ]
        );
    }
}
