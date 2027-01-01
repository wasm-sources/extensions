#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;

use std::fmt::Write;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::Builder;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangacherri.com";
const SOURCE_ID: i64 = 9_127_501_903_906_189_261;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Any status", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("Hiatus", "hiatus"),
];

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Recently updated", "updated"),
    ("Newly added", "added"),
    ("Most viewed", "popular"),
    ("Most chapters", "chapters"),
    ("Title A–Z", "title"),
    ("Title Z–A", "title_desc"),
];

const SORT_DEFAULT: i32 = 2;

pub struct MangaCherri {
    info: SourceInfo,
    net: Net,
}

impl MangaCherri {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MangaCherri".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MangaCherri ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn url(path: &[&str]) -> Result<Url, SourceError> {
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?;
            segments.clear();
            for segment in path {
                segments.push(segment);
            }
        }
        Ok(url)
    }

    fn manga_url(manga: &SManga) -> Result<String, SourceError> {
        Ok(Self::url(&["title", &manga.url])?.into())
    }

    fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
        Ok(Self::url(&["read", &chapter.url])?.into())
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid response url: {error}")))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn fetch_genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        let (doc, _) = self.get_document(Self::url(&["manga"])?.as_str()).await?;
        let options = selector("form.cherri-filter select[name=genre] option")?;
        let mut genres = Vec::new();
        for option in doc.select(&options) {
            let Some(value) = option
                .attr("value")
                .map(str::trim)
                .filter(|value| !value.is_empty())
            else {
                continue;
            };
            genres.push((jsoup_text(option), value.to_owned()));
        }
        Ok(genres)
    }

    async fn browse(&self, page: i32, params: &[(&str, &str)]) -> Result<MangasPage, SourceError> {
        let mut url = Self::url(&["manga"])?;
        let mut query = params
            .iter()
            .filter(|(_, value)| !value.is_empty())
            .map(|(key, value)| format!("{}={}", query_encode(key), query_encode(value)))
            .collect::<Vec<_>>();
        if page > 1 {
            query.push(format!("page={page}"));
        }
        if !query.is_empty() {
            url.set_query(Some(&query.join("&")));
        }
        let (doc, base) = self.get_document(url.as_str()).await?;
        let cards = selector("article.cherri-list-card")?;
        let mut mangas = Vec::new();
        for card in doc.select(&cards) {
            let link = card
                .select(&selector("h2 a")?)
                .next()
                .ok_or_else(|| SourceError::Other("missing card link".to_owned()))?;
            mangas.push(SManga {
                url: path_id(&base, link)?,
                title: Some(jsoup_text(link)),
                thumbnail_url: card
                    .select(&selector("img")?)
                    .next()
                    .map(|image| abs_url(&base, image, "src")),
                genre: genres_of(card, ".cherri-detail__chips a")?,
                status: to_status(
                    card.select(&selector("small.eyebrow")?)
                        .next()
                        .map(jsoup_text)
                        .as_deref(),
                ),
                ..SManga::default()
            });
        }
        let has_next_page = doc
            .select(&selector("nav.pager a")?)
            .any(|link| own_text(link).to_lowercase().contains("next"));
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }
}

#[async_trait]
impl Source for MangaCherri {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUS_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Order".to_owned(),
                values: SORT_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: SORT_DEFAULT,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
        ])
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
        self.browse(page, &[("sort", "popular")]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, &[("sort", "updated")]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut params: Vec<(String, String)> = Vec::new();
        if !query.trim().is_empty() {
            params.push(("q".to_owned(), query.to_owned()));
        }
        let genres = if filters.iter().any(|change| change.select_state.is_some()) {
            self.fetch_genres().await?
        } else {
            Vec::new()
        };
        let mut selections: Vec<(&str, Vec<(&str, &str)>, i32)> = Vec::new();
        let mut genres_with_any: Vec<(&str, &str)> = vec![("Every genre", "")];
        genres_with_any.extend(
            genres
                .iter()
                .map(|(label, slug)| (label.as_str(), slug.as_str())),
        );
        if !genres.is_empty() {
            selections.push(("genre", genres_with_any, 0));
        }
        selections.push(("status", STATUS_OPTIONS.to_vec(), 0));
        selections.push(("sort", SORT_OPTIONS.to_vec(), SORT_DEFAULT));
        for (position, (param, options, default)) in selections.iter().enumerate() {
            let Ok(position) = i32::try_from(position) else {
                continue;
            };
            let state = filters
                .iter()
                .find(|change| change.position == position)
                .and_then(|change| change.select_state)
                .unwrap_or(*default);
            let Ok(state) = usize::try_from(state) else {
                continue;
            };
            if let Some((_, value)) = options.get(state)
                && !value.is_empty()
            {
                params.push(((*param).to_owned(), (*value).to_owned()));
            }
        }
        let borrowed: Vec<(&str, &str)> = params
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        self.browse(page, &borrowed).await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_document(&Self::manga_url(&manga)?).await?;
        let details = doc
            .select(&selector(".cherri-detail")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga details".to_owned()))?;
        let title = jsoup_text(
            details
                .select(&selector("h1")?)
                .next()
                .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?,
        );
        manga.title = Some(title.clone());
        manga.thumbnail_url = details
            .select(&selector(".cherri-detail__cover img")?)
            .next()
            .map(|image| abs_url(&base, image, "src"));
        manga.author = details
            .select(&selector(".cherri-detail__copy > p > strong")?)
            .next()
            .map(jsoup_text);
        manga.genre = genres_of(details, ".cherri-detail__chips a")?;
        manga.status = to_status(
            details
                .select(&selector(".cherri-detail__copy > p.eyebrow")?)
                .next()
                .map(jsoup_text)
                .as_deref(),
        );
        let votes = stat(details, "VOTES")?
            .map(|votes| votes.replace(',', ""))
            .and_then(|votes| votes.parse::<i64>().ok())
            .filter(|votes| *votes > 0);
        let rating = if votes.is_some() {
            stat(details, "RATING")?
                .map(|rating| rating.trim_start_matches('★').trim().to_owned())
                .and_then(|rating| rating.parse::<f64>().ok())
        } else {
            None
        };
        let mut description = Builder::default();
        description.rating(rating, 5.0, votes);
        description.info(&[first_bloomed(&doc)?.as_deref()]);
        description.description(
            details
                .select(&selector(".cherri-detail__description")?)
                .next(),
            &base,
        );
        manga.alt_titles = alt_titles(details, &title)?;
        description.alt_titles(&manga.alt_titles);
        manga.rating = rating.and_then(|v| {
            ext_common::metadata::rating_from_scale(
                v,
                5.0,
                votes.and_then(|n| i32::try_from(n).ok()),
            )
        });
        manga.description = description.build();
        manga.initialized = true;

        let rows = selector("[data-chapter-list] a[data-chapter-row]")?;
        let strong = selector("strong")?;
        let time = selector("time")?;
        let mut chapter_list = Vec::new();
        for row in doc.select(&rows) {
            let name = jsoup_text(
                row.select(&strong)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?,
            );
            let date_upload = row
                .select(&time)
                .next()
                .and_then(|time| time.attr("datetime").map(str::trim).map(ToOwned::to_owned))
                .filter(|datetime| !datetime.is_empty())
                .map_or(0, |datetime| parse_instant(&datetime));
            chapter_list.push(SChapter {
                url: path_id(&base, row)?,
                name,
                date_upload,
                ..SChapter::default()
            });
        }
        Ok(MangaUpdate {
            manga,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url).transpose()?;
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Self::chapter_url(chapter).map(Some))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_document(&Self::chapter_url(chapter)?).await?;
        Ok(doc
            .select(&selector("[data-cherri-reader] img[data-page]")?)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "src")),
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(inner) if inner.name() == "br" => Some(" "),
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

fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    match element.attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn path_id(base: &Url, element: ElementRef<'_>) -> Result<String, SourceError> {
    let href = abs_url(base, element, "href");
    let url = Url::parse(&href)
        .map_err(|error| SourceError::Other(format!("invalid link {href}: {error}")))?;
    url.path_segments()
        .and_then(|mut segments| segments.nth(1))
        .map(ToOwned::to_owned)
        .ok_or_else(|| SourceError::Other(format!("link without id: {href}")))
}

fn query_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        if byte == b' ' {
            out.push('+');
        } else if byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'.'
                    | b'_'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'('
                    | b')'
                    | b'*'
                    | b','
                    | b';'
                    | b':'
                    | b'@'
                    | b'/'
                    | b'?'
                    | b'['
                    | b']'
            )
        {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn to_status(text: Option<&str>) -> i32 {
    let text = text.map_or_else(String::new, str::to_lowercase);
    if text.contains("ongoing") {
        1
    } else if text.contains("completed") {
        2
    } else if text.contains("hiatus") {
        3
    } else {
        0
    }
}

fn genres_of(parent: ElementRef<'_>, css: &str) -> Result<Option<String>, SourceError> {
    let genres = parent
        .select(&selector(css)?)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    Ok((!genres.is_empty()).then_some(genres))
}

fn stat(details: ElementRef<'_>, label: &str) -> Result<Option<String>, SourceError> {
    let needle = label.to_lowercase();
    let divs = selector(".cherri-detail__stats > div")?;
    let small = selector("small")?;
    let strong = selector("strong")?;
    Ok(details
        .select(&divs)
        .find(|div| {
            div.select(&small)
                .any(|small| own_text(small).to_lowercase().contains(&needle))
        })
        .and_then(|div| div.select(&strong).next())
        .map(jsoup_text))
}

fn first_bloomed(doc: &Html) -> Result<Option<String>, SourceError> {
    let Some(element) = doc
        .select(&selector("p.eyebrow")?)
        .find(|element| own_text(*element).to_lowercase().contains("first bloomed"))
    else {
        return Ok(None);
    };
    let text = jsoup_text(element);
    Ok(Some(text.split_once('·').map_or_else(
        || text.clone(),
        |(_, after)| after.to_owned(),
    )))
}

fn alt_titles(details: ElementRef<'_>, title: &str) -> Result<Vec<String>, SourceError> {
    let Some(text) = details
        .select(&selector(".cherri-detail__alt")?)
        .next()
        .map(jsoup_text)
    else {
        return Ok(Vec::new());
    };
    Ok(text
        .split("; ")
        .map(ToOwned::to_owned)
        .filter(|alternative| alternative != title)
        .collect())
}

fn parse_instant(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_uris_with_encoded_path_segments() {
        assert_eq!(
            MangaCherri::url(&["title", "/zzzz-missing"])
                .unwrap()
                .as_str(),
            "https://mangacherri.com/title/%2Fzzzz-missing"
        );
        assert_eq!(
            MangaCherri::url(&["read", "37905"]).unwrap().as_str(),
            "https://mangacherri.com/read/37905"
        );
        assert_eq!(
            MangaCherri::url(&["manga"]).unwrap().as_str(),
            "https://mangacherri.com/manga"
        );
    }

    #[test]
    fn encodes_query_values_like_okhttp() {
        assert_eq!(query_encode("love"), "love");
        assert_eq!(query_encode("a b"), "a+b");
        assert_eq!(query_encode("a&b"), "a%26b");
        assert_eq!(query_encode("a+b"), "a%2Bb");
    }

    #[test]
    fn maps_status_labels() {
        assert_eq!(to_status(Some("COMPLETED STORY")), 2);
        assert_eq!(to_status(Some("ONGOING STORY")), 1);
        assert_eq!(to_status(Some("ON HIATUS")), 3);
        assert_eq!(to_status(None), 0);
    }

    #[test]
    fn parses_iso_instants() {
        assert_eq!(
            parse_instant("2026-06-19T17:21:44+00:00"),
            1_781_889_704_000
        );
        assert_eq!(parse_instant("nope"), 0);
    }
}
