#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://kusowanka.com";
const SOURCE_ID: i64 = 2_174_847_726_253_593_532;
const FILTER_HINT: &str =
    "Search text and fields take names separated by commas, with - in front to exclude";

static PUNCTUATION_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"[^\p{L}\p{N}]+").ok());

const SEARCH_KEYS: &[(&str, &str)] = &[
    ("tags", "qt_key"),
    ("artists", "qa_key"),
    ("characters", "qc_key"),
    ("parodies", "qp_key"),
    ("metadatas", "qm_key"),
];

const TERM_FILTERS: &[(i32, &str, &str)] = &[
    (1_i32, "Artists", "artists"),
    (2_i32, "Characters", "characters"),
    (3_i32, "Parodies", "parodies"),
    (4_i32, "Metadatas", "metadatas"),
];

#[derive(Deserialize)]
struct Term {
    id: String,
    name: String,
}

pub struct Kusowanka {
    info: SourceInfo,
    net: Net,
}

impl Kusowanka {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Kusowanka".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Kusowanka ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn post_url(id: &str) -> Result<Url, SourceError> {
        let mut url =
            Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid base url".to_owned()))?
            .push("post")
            .push(id)
            .push("");
        Ok(url)
    }

    fn post_id(url: &Url) -> Option<String> {
        url.path_segments()?.nth(1).map(str::to_owned)
    }

    async fn fetch(&self, url: Url) -> Result<Response, SourceError> {
        self.net.send(Request::get(url.as_str())).await?.success()
    }

    async fn fetch_html(&self, url: Url) -> Result<(Html, Url), SourceError> {
        let response = self.fetch(url).await?;
        let doc = Html::parse_document(&response.text());
        let base = base_url(&doc, &response)?;
        Ok((doc, base))
    }

    async fn get_post_list(&self, url: Url) -> Result<MangasPage, SourceError> {
        let response = self.fetch(url).await?;
        let doc = Html::parse_document(&response.text());
        let base = base_url(&doc, &response)?;
        let mangas = post_mangas(&doc, ".box_thumbs", &base)?;
        let has_next_page = first(&doc, ".pagination li:last-child:not(.disabled)").is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn find_term(&self, kind: &str, name: &str) -> Result<Option<String>, SourceError> {
        let wanted = words(name);
        let term_name = wanted
            .split(' ')
            .filter(|word| word.chars().count() > 2)
            .collect::<Vec<_>>()
            .join(" ");
        let mut url =
            Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid base url".to_owned()))?
            .extend(["inc", "search.php"]);
        url.query_pairs_mut()
            .append_pair("type", kind)
            .append_pair("name", &term_name);
        let response = self
            .net
            .send(Request::get(url.as_str()).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        let terms: Vec<Term> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(terms
            .into_iter()
            .find(|term| words(&decode_entities(&term.name)) == wanted)
            .map(|term| term.id))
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
impl Source for Kusowanka {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut filters = vec![Filter::Header {
            name: FILTER_HINT.to_owned(),
        }];
        filters.extend(TERM_FILTERS.iter().map(|(_, label, _)| Filter::Text {
            name: (*label).to_owned(),
            default: String::new(),
        }));
        Ok(filters)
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url =
            Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut().append_pair("page", &page.to_string());
        self.get_post_list(url).await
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
        let mut fields = vec![("tags", query.to_owned())];
        for (position, _, kind) in TERM_FILTERS {
            let state = filters
                .iter()
                .find(|change| change.position == *position)
                .and_then(|change| change.text_state.clone())
                .unwrap_or_default();
            fields.push((*kind, state));
        }
        let mut url =
            Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid base url".to_owned()))?
            .extend(["search", ""]);
        for (kind, text) in fields {
            let mut ids = String::new();
            for term in text
                .split(',')
                .map(str::trim)
                .filter(|term| !term.is_empty())
            {
                let name = term.strip_prefix('-').unwrap_or(term).trim();
                let Some(id) = self.find_term(kind, name).await? else {
                    return Ok(MangasPage {
                        mangas: Vec::new(),
                        has_next_page: false,
                    });
                };
                let sign = if term.starts_with('-') { '-' } else { '+' };
                ids.push(sign);
                ids.push_str(&id);
                ids.push(',');
            }
            let key = SEARCH_KEYS
                .iter()
                .find(|(name, _)| *name == kind)
                .map_or(kind, |(_, key)| *key);
            url.query_pairs_mut().append_pair(key, &ids);
        }
        url.query_pairs_mut().append_pair("page", &page.to_string());
        self.get_post_list(url).await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.fetch_html(Self::post_url(&manga.url)?).await?;
        manga.title = Some(format!("Post {}", manga.url));
        let artist = joined_text(&doc, ".artists_list a");
        manga.artist.clone_from(&artist);
        manga.author = artist;
        manga.genre = joined_text(&doc, ".tags_list a");
        manga.extra_info = [
            (
                "Parodies",
                Some(field_values(&doc, ".parodies_list a").join(", ")),
            ),
            (
                "Characters",
                Some(field_values(&doc, ".characters_list a").join(", ")),
            ),
        ]
        .into_iter()
        .filter_map(|(label, value)| {
            Some(ext_common::api::ExtraInfo {
                label: label.into(),
                value: value.filter(|v| !v.trim().is_empty())?,
            })
        })
        .collect();
        manga.description = description(&doc);
        manga.thumbnail_url = post_image(&doc, &base).or_else(|| manga.thumbnail_url.clone());
        manga.status = 2;
        manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
        manga.initialized = true;
        let chapter = SChapter {
            url: manga.url.clone(),
            name: "Post".to_owned(),
            ..SChapter::default()
        };
        Ok(MangaUpdate {
            manga,
            chapters: vec![chapter],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga
            .map(|manga| Self::post_url(&manga.url).map(|url| url.to_string()))
            .transpose()?;
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Self::post_url(&chapter.url).map(|url| Some(url.to_string())))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.fetch_html(Self::post_url(&chapter.url)?).await?;
        let Some(image) = post_image(&doc, &base) else {
            return Ok(Vec::new());
        };
        let original_type = first(&doc, "button.expand").and_then(|button| {
            button
                .attr("data-type")
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        });
        let image_url = original_type.map_or_else(
            || image.clone(),
            |extension| {
                let stem = image
                    .rsplit_once('.')
                    .map_or(image.as_str(), |(stem, _)| stem);
                format!("{}.{extension}", stem.replace("/samples/", "/original/"))
            },
        );
        Ok(vec![Page {
            index: 0,
            url: String::new(),
            image_url: Some(image_url),
            music_key: None,
        }])
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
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

impl Kusowanka {
    pub async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != Some("kusowanka.com") {
            return Ok(None);
        }
        if url.path_segments().and_then(|mut segments| segments.next()) != Some("post") {
            return Ok(None);
        }
        let Some(id) = Self::post_id(url) else {
            return Ok(None);
        };
        let manga = SManga {
            url: id,
            ..SManga::default()
        };
        let update = self.manga_update(manga, Vec::new(), true, false).await?;
        Ok(Some(update.manga))
    }

    pub async fn mangas_by_url(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        let on_site = url.host_str() == base.host_str();
        let is_post = url.path_segments().and_then(|mut segments| segments.next()) == Some("post");
        if !on_site || is_post {
            let mangas = self.manga_by_url(url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let mut target = url.clone();
        target
            .query_pairs_mut()
            .clear()
            .append_pair("page", &page.to_string());
        self.get_post_list(target).await
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn first<'a>(doc: &'a Html, css: &str) -> Option<ElementRef<'a>> {
    let sel = selector(css).ok()?;
    doc.select(&sel).next()
}

fn base_url(doc: &Html, response: &Response) -> Result<Url, SourceError> {
    let parsed = Url::parse(&response.url)
        .map_err(|error| SourceError::Other(format!("invalid url {}: {error}", response.url)))?;
    if let Ok(sel) = Selector::parse("base[href]")
        && let Some(element) = doc.select(&sel).next()
        && let Some(href) = element.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn joined_text(doc: &Html, css: &str) -> Option<String> {
    let sel = selector(css).ok()?;
    let text = doc
        .select(&sel)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    (!text.is_empty()).then_some(text)
}

fn has_class(element: ElementRef<'_>, class: &str) -> bool {
    element.value().classes().any(|name| name == class)
}

fn post_mangas(doc: &Html, list_css: &str, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let list_sel = selector(list_css)?;
    let anchor_sel = selector("a")?;
    let mp4_sel = selector(".box_preview.mp4")?;
    let bg_sel = selector("[data-bg]")?;
    let mut mangas = Vec::new();
    for list in doc.select(&list_sel) {
        for child in list.children() {
            let Some(item) = ElementRef::wrap(child) else {
                continue;
            };
            if !has_class(item, "box_thumb")
                || has_class(item, "blacklisted")
                || item.select(&mp4_sel).next().is_some()
            {
                continue;
            }
            let href = item
                .select(&anchor_sel)
                .next()
                .map_or_else(String::new, |anchor| abs_url(base, anchor, "href"));
            let parsed = Url::parse(&href)
                .map_err(|error| SourceError::Other(format!("invalid post url {href}: {error}")))?;
            let Some(id) = Kusowanka::post_id(&parsed) else {
                return Err(SourceError::Other(format!("post url without id: {href}")));
            };
            let thumbnail = item
                .select(&bg_sel)
                .next()
                .map(|element| abs_url(base, element, "data-bg"));
            mangas.push(SManga {
                url: id.clone(),
                title: Some(format!("Post {id}")),
                thumbnail_url: thumbnail,
                ..SManga::default()
            });
        }
    }
    Ok(mangas)
}

fn post_image(doc: &Html, base: &Url) -> Option<String> {
    if first(doc, ".post_image .alert").is_some() {
        return None;
    }
    first(doc, ".preview_image img").map(|img| abs_url(base, img, "data-src"))
}

fn description(doc: &Html) -> Option<String> {
    let parodies = field_values(doc, ".parodies_list a");
    let characters = field_values(doc, ".characters_list a");
    let mut sections: Vec<String> = Vec::new();
    for (label, values) in [("Parodies", parodies), ("Characters", characters)] {
        if values.is_empty() {
            continue;
        }
        let value = values.join(", ");
        if value.trim().is_empty() {
            continue;
        }
        let text = format!(
            "**{}:** {}",
            escape_markdown(label),
            escape_markdown(value.trim())
        );
        if let Some(last) = sections.last_mut() {
            last.push_str(" · ");
            last.push_str(&text);
        } else {
            sections.push(text);
        }
    }
    let joined = sections.join("\n\n");
    (!joined.is_empty()).then_some(joined)
}

fn field_values(doc: &Html, css: &str) -> Vec<String> {
    let Ok(sel) = Selector::parse(css) else {
        return Vec::new();
    };
    doc.select(&sel)
        .map(jsoup_text)
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
        .collect()
}

fn words(text: &str) -> String {
    PUNCTUATION_RE
        .as_ref()
        .map_or_else(
            || text.to_lowercase(),
            |pattern| pattern.replace_all(&text.to_lowercase(), " ").into_owned(),
        )
        .trim()
        .to_owned()
}

fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.lines().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let line = line.trim_start_matches([' ', '\t']);
        if starts_block(line) {
            out.push('\\');
        }
        out.push_str(&escape_inline(line));
    }
    out
}

fn starts_block(line: &str) -> bool {
    let chars: Vec<char> = line.chars().collect();
    match chars.first() {
        Some('>') => true,
        Some('#') => {
            let hashes = chars.iter().take_while(|c| **c == '#').count();
            hashes <= 6 && chars.get(hashes).is_none_or(|c| c.is_whitespace())
        }
        Some('-' | '+') => chars.get(1).is_none_or(|c| c.is_whitespace()),
        Some('~') => {
            line.starts_with("~~~")
                || chars
                    .iter()
                    .all(|c| matches!(c, '-' | '=' | ':' | '|' | '~' | ' ' | '\t'))
        }
        Some('=' | ':' | '|') => chars
            .iter()
            .all(|c| matches!(c, '-' | '=' | ':' | '|' | '~' | ' ' | '\t')),
        _ => false,
    }
}

fn escape_inline(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for (index, character) in line.char_indices() {
        match character {
            '\\' | '*' | '_' | '[' | ']' | '<' => {
                out.push('\\');
                out.push(character);
            }
            '`' if line[index + 1..].contains('`') => {
                out.push('\\');
                out.push(character);
            }
            _ => out.push(character),
        }
    }
    out
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        rest = &rest[index..];
        let Some(end) = rest[..rest.len().min(12)].find(';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let decoded = if let Some(hex) = entity
            .strip_prefix("#x")
            .or_else(|| entity.strip_prefix("#X"))
        {
            u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
        } else if let Some(dec) = entity.strip_prefix('#') {
            dec.parse::<u32>().ok().and_then(char::from_u32)
        } else {
            match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some('\u{a0}'),
                _ => None,
            }
        };
        if let Some(c) = decoded {
            out.push(c);
            rest = &rest[end + 1..];
        } else {
            out.push('&');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn post_urls_match_the_site() {
        assert_eq!(
            Kusowanka::post_url("13638327").map(|url| url.to_string()),
            Ok("https://kusowanka.com/post/13638327/".to_owned())
        );
        assert_eq!(
            Kusowanka::post_url("/zzzz-missing").map(|url| url.to_string()),
            Ok("https://kusowanka.com/post/%2Fzzzz-missing/".to_owned())
        );
    }

    #[test]
    fn words_fold_case_and_punctuation_the_way_the_lookup_does() {
        assert_eq!(words("  Love   Train!  "), "love train");
        assert_eq!(words("kofuku (reitouko)"), "kofuku reitouko");
        assert_eq!(words("C++"), "c");
    }

    #[test]
    fn entities_are_decoded_before_matching() {
        assert_eq!(decode_entities("A &amp; B"), "A & B");
        assert_eq!(decode_entities("&#65;&#x42;"), "AB");
        assert_eq!(decode_entities("alone & well"), "alone & well");
    }

    #[test]
    fn markdown_is_escaped_like_the_description_helper() {
        assert_eq!(
            escape_markdown("ender lilies: quietus"),
            "ender lilies: quietus"
        );
        assert_eq!(escape_markdown("a *b* [c]"), "a \\*b\\* \\[c\\]");
    }

    #[test]
    fn box_thumb_lists_skip_blurred_video_and_blank_entries() {
        let doc = Html::parse_document(
            r#"<div class="box_thumbs">
                 <div class="box_thumb"><a href="/post/1/"></a><div data-bg="/t1.jpg"></div></div>
                 <div class="box_thumb blacklisted"><a href="/post/2/"></a></div>
                 <div class="box_thumb"><a href="/post/3/"></a><div class="box_preview mp4"></div></div>
               </div>"#,
        );
        let base = Url::parse(BASE_URL).expect("base");
        let mangas = post_mangas(&doc, ".box_thumbs", &base).expect("mangas");
        assert_eq!(mangas.len(), 1);
        assert_eq!(mangas.first().unwrap().url, "1");
        assert_eq!(mangas.first().unwrap().title.as_deref(), Some("Post 1"));
        assert_eq!(
            mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://kusowanka.com/t1.jpg")
        );
    }
}
