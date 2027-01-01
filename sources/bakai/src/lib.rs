#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://bakai.org";
const SOURCE_ID: i64 = 1_652_448_748_031_658_277;
const RATE_LIMIT_MESSAGE: &str = "Wait 1 second before retrying or login to speed up";

const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
    "center",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dd",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "frame",
    "frameset",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hgroup",
    "hr",
    "html",
    "legend",
    "li",
    "main",
    "menu",
    "menuitem",
    "nav",
    "ol",
    "optgroup",
    "option",
    "p",
    "param",
    "pre",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "title",
    "tr",
    "ul",
];

pub struct Bakai {
    info: SourceInfo,
    net: Net,
}

impl Bakai {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Bakai".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Bakai ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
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
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut out = String::new();
    for node in element.descendants() {
        match node.value() {
            Node::Text(text) => append_normalised(&mut out, &text.text),
            Node::Element(inner) => {
                let name = inner.name();
                if !out.is_empty()
                    && !out.ends_with(' ')
                    && (name == "br" || BLOCK_TAGS.contains(&name))
                {
                    out.push(' ');
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    out.trim_end_matches(' ').to_owned()
}

fn append_normalised(out: &mut String, text: &str) {
    for character in text.chars() {
        if matches!(character, ' ' | '\t' | '\n' | '\r' | '\u{c}') {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
        } else {
            out.push(character);
        }
    }
}

fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    match element.attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn strip_domain(raw: &str) -> String {
    Url::parse(raw).map_or_else(
        |_| raw.to_owned(),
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

fn query_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'*' | b'%') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn parse_instant(raw: Option<&str>) -> i64 {
    raw.and_then(|text| chrono::DateTime::parse_from_rfc3339(text.trim()).ok())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn info_values(doc: &Html, label: &str) -> Vec<String> {
    let Ok(row_sel) = Selector::parse(".mangaInfoBox__row") else {
        return Vec::new();
    };
    let Ok(label_sel) = Selector::parse(".mangaInfoBox__label") else {
        return Vec::new();
    };
    let Ok(value_sel) = Selector::parse(".mangaInfoBox__value a") else {
        return Vec::new();
    };
    let needle = label.to_lowercase();
    doc.select(&row_sel)
        .filter(|row| {
            row.select(&label_sel)
                .next()
                .is_some_and(|element| jsoup_text(element).to_lowercase().contains(&needle))
        })
        .flat_map(|row| row.select(&value_sel).map(jsoup_text).collect::<Vec<_>>())
        .collect()
}

fn genre_tags(doc: &Html) -> Vec<String> {
    let Ok(item_sel) = Selector::parse(".mangaGenres__item") else {
        return Vec::new();
    };
    let Ok(link_sel) = Selector::parse("a") else {
        return Vec::new();
    };
    doc.select(&item_sel)
        .filter(|item| {
            !item.select(&link_sel).any(|link| {
                link.attr("href")
                    .is_some_and(|href| href.contains("/login/"))
            })
        })
        .flat_map(|item| item.select(&link_sel).map(jsoup_text).collect::<Vec<_>>())
        .collect()
}

#[async_trait]
impl Source for Bakai {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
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
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/")).await?;
        let item_sel = selector(
            "[data-blockid^=app_tools_taMostViewedRecords] [id$=_week_panel] li.ipsData__item",
        )?;
        let link_sel = selector("a.ipsLinkPanel")?;
        let img_sel = selector(".ipsData__image img")?;
        let mut mangas = Vec::new();
        for item in doc.select(&item_sel) {
            let link = item
                .select(&link_sel)
                .next()
                .ok_or_else(|| SourceError::Other("missing item link".to_owned()))?;
            let image = item.select(&img_sel).next();
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, link, "href")),
                title: Some(
                    image
                        .and_then(|img| img.attr("alt"))
                        .unwrap_or("")
                        .to_owned(),
                ),
                thumbnail_url: image.map(|img| abs_url(&base, img, "src")),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = if page == 1 {
            format!("{BASE_URL}/home/")
        } else {
            format!("{BASE_URL}/home/page/{page}/")
        };
        let (doc, base) = self.get_doc(&url).await?;
        let item_sel = selector("article.ipsCmsEntries__item")?;
        let link_sel = selector(".ipsCmsEntries__header h2 > a")?;
        let img_sel = selector(".ipsCmsEntries__thumb img")?;
        let next_sel = selector("li.ipsPagination__next:not(.ipsPagination__inactive) > a")?;
        let mut mangas = Vec::new();
        for item in doc.select(&item_sel) {
            let link = item
                .select(&link_sel)
                .next()
                .ok_or_else(|| SourceError::Other("missing item link".to_owned()))?;
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, link, "href")),
                title: Some(jsoup_text(link)),
                thumbnail_url: item
                    .select(&img_sel)
                    .next()
                    .map(|img| abs_url(&base, img, "src")),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_sel).next().is_some(),
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{BASE_URL}/search/?q={}&page={page}&quick=1&type=cms_records1&search_and_or=and&sortby=relevancy",
            query_encode(query)
        );
        let response = self.net.send(Request::get(&url)).await?;
        if response.code == 429 {
            return Err(SourceError::Other(RATE_LIMIT_MESSAGE.to_owned()));
        }
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;

        let item_sel = selector("li.ipsStreamItem")?;
        let header_sel = selector(".ipsStreamItem__header[data-ips-hook=itemHeader]")?;
        let badge_sel = selector(".ipsStreamItem__summary i.fa-file-text")?;
        let title_sel = selector(".ipsStreamItem__title a")?;
        let thumb_sel = selector(".ipsStreamItem__content-thumb img")?;
        let next_sel = selector("li.ipsPagination__next:not(.ipsPagination__inactive) > a")?;

        let mut mangas = Vec::new();
        for item in doc.select(&item_sel) {
            if item.select(&header_sel).next().is_none() || item.select(&badge_sel).next().is_none()
            {
                continue;
            }
            let link = item
                .select(&title_sel)
                .next()
                .ok_or_else(|| SourceError::Other("missing result link".to_owned()))?;
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, link, "href")),
                title: Some(jsoup_text(link)),
                thumbnail_url: item
                    .select(&thumb_sel)
                    .next()
                    .map(|img| abs_url(&base, img, "src")),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_sel).next().is_some(),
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
        let title_sel = selector("h1")?;
        let cover_sel = selector(".mangaInfoBox__cover img")?;
        let description_sel = selector("article:not(.ipsEntry) div[data-role=commentContent]")?;
        let time_sel = selector("time")?;

        let title = doc.select(&title_sel).next().map(jsoup_text);
        let mut genre = info_values(&doc, "Tipo");
        genre.extend(info_values(&doc, "Cor"));
        genre.extend(info_values(&doc, "Parody"));
        genre.extend(genre_tags(&doc));
        let mut seen = Vec::new();
        genre.retain(|tag| {
            let keep = !seen.contains(tag);
            if keep {
                seen.push(tag.clone());
            }
            keep
        });

        let author = {
            let values = info_values(&doc, "Artista").join(", ");
            if values.is_empty() {
                None
            } else {
                Some(values)
            }
        };

        let details = SManga {
            title: title.clone().or_else(|| manga.title.clone()),
            thumbnail_url: doc
                .select(&cover_sel)
                .next()
                .map(|img| abs_url(&base, img, "src")),
            author,
            genre: Some(genre.join(", ")),
            description: doc
                .select(&description_sel)
                .next()
                .map(jsoup_text)
                .filter(|text| text != "-"),
            status: 2,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            ..manga
        };

        let chapter = SChapter {
            name: title.unwrap_or_else(|| "Chapter".to_owned()),
            url: strip_domain(base.as_str()),
            date_upload: parse_instant(
                doc.select(&time_sel)
                    .next()
                    .and_then(|element| element.attr("datetime")),
            ),
            ..SChapter::default()
        };

        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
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
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        let image_sel = selector("img[class*=Reader]")?;
        Ok(doc
            .select(&image_sel)
            .enumerate()
            .map(|(index, image)| {
                let mut url = abs_url(&base, image, "data-src");
                if url.is_empty() {
                    url = abs_url(&base, image, "src");
                }
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(url),
                    music_key: None,
                }
            })
            .collect())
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
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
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
    fn instants_are_parsed_as_iso8601() {
        assert_eq!(
            parse_instant(Some("2026-11-30T12:59:00Z")),
            1_796_043_540_000
        );
        assert_eq!(parse_instant(Some("not a date")), 0);
        assert_eq!(parse_instant(None), 0);
    }

    #[test]
    fn search_pages_are_built_like_okhttp() {
        assert_eq!(
            format!("/search/?q={}", query_encode("love")),
            "/search/?q=love"
        );
        assert_eq!(query_encode("a b&c"), "a%20b%26c");
    }
}
