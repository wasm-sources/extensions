#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod filters;
mod html;

use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ext_common::api::{
    ChapterStats, Fetched, Filter, FilterChange, MangaStats, MangaUpdate, MangasPage, Page,
    PrefValue, Preference, SChapter, SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::metadata::{chapter_number_string, comic_type_language};
use ext_common::{Net, Request};
use scraper::{Html, Selector};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::parse_date;
use crate::filters::{GENRES, STATUSES, TYPES, build_filters, selected_values, sort_value};
use crate::html::{abs_url, doc_base_url, has_class, jsoup_text, parse_selector, strip_domain};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://lector.ragnascan.xyz";
const SOURCE_ID: i64 = 6_003_330_990_591_348_231;
const SOURCE_NAME: &str = "Ragna Scans";

pub struct RagnaScans {
    info: SourceInfo,
    net: Net,
}

impl RagnaScans {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base))
    }

    fn parse_list(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
        let cards = parse_selector(".mod-grid .mod-card")?;
        let titles = parse_selector(".mod-card-title")?;
        let covers = parse_selector(".mod-card-cover")?;
        let page_buttons = parse_selector(".mod-pg-btn")?;
        let mut mangas = Vec::new();
        for card in document.select(&cards) {
            let Some(title) = card.select(&titles).next().map(jsoup_text) else {
                return Err(SourceError::Other("missing manga title".to_owned()));
            };
            mangas.push(SManga {
                url: strip_domain(&abs_url(base, card, "href")),
                title: Some(title),
                thumbnail_url: card
                    .select(&covers)
                    .next()
                    .map(|cover| abs_url(base, cover, "src")),
                update_strategy: UpdateStrategy::AlwaysUpdate,
                ..SManga::default()
            });
        }
        let has_next_page = document
            .select(&page_buttons)
            .any(|button| jsoup_text(button).to_lowercase().contains("sig"));
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn parse_details(document: &Html, base: &Url) -> Result<SManga, SourceError> {
        let titles = parse_selector("h1")?;
        let title = document
            .select(&titles)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let covers = parse_selector(".cover-wrapper img")?;
        let people = parse_selector(".flex.flex-wrap.items-center.gap-x-3 span")?;
        let synopsis = parse_selector("#sinopsisWrapper p")?;
        let rows = parse_selector(".meta-table .meta-row")?;
        let labels = parse_selector(".meta-label")?;
        let values = parse_selector(".meta-value")?;
        let links = parse_selector(".meta-value a")?;

        let author = labelled_value(document, &people, "Autor:");
        let artist = labelled_value(document, &people, "Ilustrador:");
        let description = document
            .select(&synopsis)
            .next()
            .map(|el| {
                ext_common::markdown::html_to_markdown(&el.inner_html(), base.as_str(), false)
            })
            .filter(|text| !text.trim().is_empty());

        let mut genre = None;
        let mut status = 0;
        let mut original_language = None;
        for row in document.select(&rows) {
            let label = row
                .select(&labels)
                .next()
                .map_or_else(String::new, |label| jsoup_text(label).to_lowercase());
            if label.contains("género") && genre.is_none() {
                let names = genre_names(row, &links);
                genre = (!names.is_empty()).then_some(names);
            } else if label.contains("estado") {
                let text = row
                    .select(&values)
                    .next()
                    .map(|value| jsoup_text(value).to_lowercase());
                status = match text.as_deref() {
                    Some("emision" | "en emisión" | "en emision") => 1,
                    Some("finalizado") => 2,
                    Some("hiatus" | "pausado") => 6,
                    Some("cancelado") => 5,
                    _ => 0,
                };
            } else if label == "tipo" {
                original_language = row
                    .select(&values)
                    .next()
                    .and_then(|value| comic_type_language(&jsoup_text(value)))
                    .map(str::to_owned);
            }
        }
        let follow_sel = parse_selector("#btnSeguirCount")?;
        let followers = document
            .select(&follow_sel)
            .next()
            .and_then(|el| parse_count(&jsoup_text(el)));

        let mut memo = Map::new();
        if let Some(slug) = base.path_segments().and_then(|mut segments| {
            (segments.next() == Some("manga"))
                .then(|| segments.next())
                .flatten()
        }) && !slug.is_empty()
        {
            memo.insert("slug".to_owned(), Value::from(slug));
        }

        Ok(SManga {
            url: String::new(),
            title: Some(title),
            author,
            artist,
            description,
            genre,
            status,
            original_language,
            stats: MangaStats {
                followers,
                ..MangaStats::default()
            },
            thumbnail_url: document
                .select(&covers)
                .next()
                .map(|cover| abs_url(base, cover, "src")),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo,
            ..Default::default()
        })
    }

    fn parse_chapters(document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
        let items = parse_selector("#chaptersContainer .chapter-item")?;
        let titles = parse_selector(".chapter-item-title h4")?;
        let dates = parse_selector(".chapter-item-date")?;
        let meta = parse_selector(".chapter-item-meta span")?;
        let locks = parse_selector(".ph-lock-key")?;
        let mut chapters = Vec::new();
        for item in document.select(&items) {
            if has_class(item, "locked-neon") || item.select(&locks).next().is_some() {
                continue;
            }
            let Some(title) = item.select(&titles).next().map(jsoup_text) else {
                return Err(SourceError::Other("missing chapter title".to_owned()));
            };
            let date = item.select(&dates).next().map(jsoup_text);
            let num = item
                .value()
                .attr("data-chapter-number")
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|n| n.is_finite());
            let views = item
                .select(&meta)
                .next()
                .and_then(|el| parse_count(&jsoup_text(el)));
            chapters.push(SChapter {
                url: strip_domain(&abs_url(base, item, "href")),
                name: title.strip_suffix(".00").unwrap_or(&title).to_owned(),
                chapter_number: -1.0,
                number: num.map(chapter_number_string),
                date_upload: parse_date(date.as_deref()),
                stats: ChapterStats {
                    views,
                    ..ChapterStats::default()
                },
                scanlator: None,
                memo: Map::new(),
                ..Default::default()
            });
        }
        Ok(chapters)
    }

    fn manga_url(manga: &SManga) -> String {
        manga.memo.get("slug").and_then(Value::as_str).map_or_else(
            || format!("{BASE_URL}{}", manga.url),
            |slug| format!("{BASE_URL}/manga/{slug}"),
        )
    }

    fn decode_verify(raw: &str) -> Option<String> {
        let decoded = STANDARD.decode(raw.as_bytes()).ok()?;
        let text: String = String::from_utf8_lossy(&decoded).chars().rev().collect();
        if text.starts_with("http") {
            Some(text)
        } else if text.starts_with("//") {
            Some(format!("https:{text}"))
        } else {
            Some(format!("{BASE_URL}{text}"))
        }
    }
}

fn genre_names(row: scraper::ElementRef<'_>, links: &Selector) -> String {
    row.select(links)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ")
}

fn labelled_value(document: &Html, selector: &Selector, label: &str) -> Option<String> {
    document
        .select(selector)
        .map(jsoup_text)
        .find(|text| text.contains(label))
        .and_then(|text| {
            text.split_once(label)
                .map(|(_, value)| value.trim().to_owned())
        })
        .filter(|value| value != "Desconocido")
}

fn parse_count(text: &str) -> Option<i64> {
    let cleaned: String = text
        .chars()
        .filter(|c| {
            c.is_ascii_digit() || matches!(c, '.' | ',' | 'k' | 'K' | 'm' | 'M' | 'b' | 'B')
        })
        .collect();
    if cleaned.is_empty() {
        return None;
    }
    let last = cleaned.chars().last()?;
    let (num_part, multiplier) = match last {
        'k' | 'K' => (&cleaned[..cleaned.len() - 1], 1_000.0),
        'm' | 'M' => (&cleaned[..cleaned.len() - 1], 1_000_000.0),
        'b' | 'B' => (&cleaned[..cleaned.len() - 1], 1_000_000_000.0),
        _ => (cleaned.as_str(), 1.0),
    };
    let normalized = if multiplier > 1.0 {
        num_part.replace(',', ".")
    } else {
        num_part.replace([',', '.'], "")
    };
    let value = normalized.parse::<f64>().ok()?;
    let scaled = (value * multiplier).round();
    if !scaled.is_finite() || scaled < 0.0 {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "scaled is finite and non-negative"
    )]
    Some(scaled as i64)
}

#[async_trait]
impl Source for RagnaScans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters())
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
        let (document, base) = self
            .get_doc(&format!(
                "{BASE_URL}/directorio.php?page={page}&orden=vistas&q="
            ))
            .await?;
        Self::parse_list(&document, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (document, base) = self
            .get_doc(&format!(
                "{BASE_URL}/directorio.php?page={page}&orden=actualizado&q="
            ))
            .await?;
        Self::parse_list(&document, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/directorio.php"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", &page.to_string());
            pairs.append_pair("q", query);
            for genre in selected_values(changes, filters::GENRE_GROUP, GENRES) {
                pairs.append_pair("generos[]", &genre);
            }
            for status in selected_values(changes, filters::STATUS_GROUP, STATUSES) {
                pairs.append_pair("estado[]", &status);
            }
            for kind in selected_values(changes, filters::TYPE_GROUP, TYPES) {
                pairs.append_pair("tipo[]", &kind);
            }
            pairs.append_pair("orden", sort_value(changes));
        }
        let (document, base) = self.get_doc(url.as_str()).await?;
        Self::parse_list(&document, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        let mut details = Self::parse_details(&document, &base)?;
        details.url.clone_from(&manga.url);
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: Self::parse_chapters(&document, &base)?,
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
        let (document, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        let images = parse_selector("#pagesContainer .page-container img")?;
        let mut pages = Vec::new();
        for (index, image) in document.select(&images).enumerate() {
            let verify = image.attr("data-verify").unwrap_or_default();
            let image_url = if verify.is_empty() {
                let src = abs_url(&base, image, "src");
                (!src.is_empty() && !src.starts_with("data:image")).then_some(src)
            } else {
                Self::decode_verify(verify)
            };
            if let Some(image_url) = image_url {
                pages.push(Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                });
            }
        }
        Ok(pages)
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
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))?;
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

    #[test]
    fn decodes_reversed_verify_urls() {
        let encoded = STANDARD.encode(
            "https://example.com/a.webp"
                .chars()
                .rev()
                .collect::<String>(),
        );
        assert_eq!(
            RagnaScans::decode_verify(&encoded).unwrap(),
            "https://example.com/a.webp"
        );
        let encoded = STANDARD.encode("//cdn.example/1.webp".chars().rev().collect::<String>());
        assert_eq!(
            RagnaScans::decode_verify(&encoded).unwrap(),
            "https://cdn.example/1.webp"
        );
        let encoded = STANDARD.encode("/leer/x/1.webp".chars().rev().collect::<String>());
        assert_eq!(
            RagnaScans::decode_verify(&encoded).unwrap(),
            "https://lector.ragnascan.xyz/leer/x/1.webp"
        );
        assert!(RagnaScans::decode_verify("!!not base64!!").is_none());
    }

    #[test]
    fn builds_the_search_url_order() {
        let mut url = Url::parse(&format!("{BASE_URL}/directorio.php")).unwrap();
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("page", "1");
            pairs.append_pair("q", "");
            pairs.append_pair("orden", "az");
        }
        assert_eq!(
            url.as_str(),
            "https://lector.ragnascan.xyz/directorio.php?page=1&q=&orden=az"
        );
    }
}
