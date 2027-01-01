mod date;
mod html;
mod markdown;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::{Regex, RegexBuilder};
use scraper::Html;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::parse_instant;
use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector, strip_domain};
use crate::markdown::{escape_markdown, to_markdown};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://xiaoaitoon.org.tr";
const SOURCE_ID: i64 = 3_151_409_498_215_291_942;
const SORT_FILTER_POSITION: i32 = 1;

const UNKNOWN_STATUS: i32 = 0;
const ONGOING_STATUS: i32 = 1;
const COMPLETED_STATUS: i32 = 2;

const SORTS: &[(&str, &str)] = &[
    ("Son Güncellenen", "latest"),
    ("Yeni", "new-manga"),
    ("Popüler", "trending"),
    ("En Çok Okunan", "views"),
    ("A-Z", "alphabet"),
];

static SIZE_SUFFIX: LazyLock<Option<Regex>> = LazyLock::new(|| {
    RegexBuilder::new(r"-\d+x\d+(\.(?:jpe?g|png|gif|webp))(?:\.webp)?$")
        .case_insensitive(true)
        .build()
        .ok()
});

pub struct Xiaoaitoon {
    info: SourceInfo,
    net: Net,
}

impl Xiaoaitoon {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Xiaoaitoon".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Xiaoaitoon ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn manga_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url.to_owned()).await?;
        let cards = parse_selector("a.release-card")?;
        let title_selector = parse_selector(".release-title")?;
        let cover_selector = parse_selector(".cover img")?;
        let mut mangas = Vec::new();
        for card in doc.select(&cards) {
            let Some(title_el) = card.select(&title_selector).next() else {
                return Err(SourceError::Other("missing .release-title".to_owned()));
            };
            let title = jsoup_text(title_el);
            if title.ends_with("[Novel]") {
                continue;
            }
            let thumbnail_url = card
                .select(&cover_selector)
                .next()
                .map(|img| to_original_size(&abs_url(&base, img, "src")))
                .filter(|url| !url.is_empty());
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, card, "href")),
                title: Some(title),
                thumbnail_url,
                artist: None,
                author: None,
                description: None,
                genre: None,
                status: UNKNOWN_STATUS,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo: Map::new(),
                ..Default::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    fn details(doc: &Html, base: &Url, url: &str) -> Result<SManga, SourceError> {
        let title_selector = parse_selector("h1.series-title")?;
        let Some(title_el) = doc.select(&title_selector).next() else {
            return Err(SourceError::Other("missing h1.series-title".to_owned()));
        };
        let cover_selector = parse_selector(".series-cover img")?;
        let thumbnail_url = doc
            .select(&cover_selector)
            .next()
            .map(|img| to_original_size(&abs_url(base, img, "src")))
            .filter(|url| !url.is_empty());
        Ok(SManga {
            url: url.to_owned(),
            title: Some(jsoup_text(title_el)),
            thumbnail_url,
            artist: None,
            author: creator(doc)?,
            alt_titles: doc
                .select(&parse_selector(".series-alt")?)
                .next()
                .map_or_else(Vec::new, |el| {
                    jsoup_text(el)
                        .split(',')
                        .map(|v| v.trim().to_owned())
                        .collect()
                }),
            description: description(doc, base)?,
            genre: genres(doc)?,
            status: status(doc)?,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        })
    }

    fn chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
        let body_selector = parse_selector("body")?;
        let logged_in = doc
            .select(&body_selector)
            .next()
            .is_some_and(|body| has_class(body, "logged-in"));
        let link_selector = parse_selector("ul.chapter-list li > a")?;
        let name_selector = parse_selector(".ch-name")?;
        let lock_selector = parse_selector(".ch-lock")?;
        let date_selector = parse_selector("time.ch-date")?;
        let mut chapters = Vec::new();
        for link in doc.select(&link_selector) {
            let Some(name_el) = link.select(&name_selector).next() else {
                return Err(SourceError::Other("missing .ch-name".to_owned()));
            };
            let title = jsoup_text(name_el);
            let locked = !logged_in && link.select(&lock_selector).next().is_some();
            let date = link
                .select(&date_selector)
                .next()
                .and_then(|time| time.attr("datetime"));
            chapters.push(SChapter {
                url: strip_domain(&abs_url(base, link, "href")),
                content_access: if locked {
                    ext_common::api::ContentAccess::Locked
                } else {
                    ext_common::api::ContentAccess::Open
                },
                name: if locked {
                    format!("🔒 {title}")
                } else {
                    title
                },
                chapter_number: -1.0,
                scanlator: None,
                date_upload: parse_instant(date),
                memo: Map::new(),
                ..Default::default()
            });
        }
        Ok(chapters)
    }
}

fn has_class(el: scraper::ElementRef<'_>, class: &str) -> bool {
    el.value()
        .attr("class")
        .is_some_and(|classes| classes.split_whitespace().any(|name| name == class))
}

fn to_original_size(url: &str) -> String {
    SIZE_SUFFIX.as_ref().map_or_else(
        || url.to_owned(),
        |regex| regex.replace(url, "$1").into_owned(),
    )
}

fn creator(doc: &Html) -> Result<Option<String>, SourceError> {
    let creator_selector = parse_selector(".series-creator")?;
    let label_selector = parse_selector(".lbl")?;
    let link_selector = parse_selector("a")?;
    let creators: Vec<String> = doc
        .select(&creator_selector)
        .filter(|block| {
            block
                .select(&label_selector)
                .next()
                .is_some_and(|label| jsoup_text(label) == "Yazar/Çizer")
        })
        .flat_map(|block| {
            block
                .select(&link_selector)
                .map(|link| jsoup_text(link))
                .collect::<Vec<_>>()
        })
        .collect();
    if creators.is_empty() {
        return Ok(None);
    }
    Ok(Some(creators.join(", ")))
}

fn genres(doc: &Html) -> Result<Option<String>, SourceError> {
    let genre_selector = parse_selector(".series-genres a.genre-tag")?;
    let names: Vec<String> = doc
        .select(&genre_selector)
        .map(|tag| jsoup_text(tag))
        .map(|name| {
            name.strip_prefix('#')
                .map_or_else(|| name.clone(), str::to_owned)
        })
        .collect();
    if names.is_empty() {
        return Ok(None);
    }
    Ok(Some(names.join(", ")))
}

fn status(doc: &Html) -> Result<i32, SourceError> {
    let selector = parse_selector(".series-stats .st-item")?;
    let text = doc.select(&selector).next().map(jsoup_text);
    Ok(match text.as_deref() {
        Some("Devam Ediyor") => ONGOING_STATUS,
        Some("Tamamlandı") => COMPLETED_STATUS,
        _ => UNKNOWN_STATUS,
    })
}

fn description(doc: &Html, base: &Url) -> Result<Option<String>, SourceError> {
    let summary_selector = parse_selector(".series-summary .summary-text")?;
    let alt_selector = parse_selector(".series-alt")?;
    let summary = doc
        .select(&summary_selector)
        .next()
        .map(|element| to_markdown(element, Some(base), false))
        .filter(|text| !text.trim().is_empty());
    let alt_titles: Vec<String> =
        doc.select(&alt_selector)
            .next()
            .map_or_else(Vec::new, |element| {
                jsoup_text(element)
                    .split(',')
                    .map(str::trim)
                    .filter(|title| !title.is_empty())
                    .map(str::to_owned)
                    .collect()
            });
    let mut sections = Vec::new();
    if let Some(summary) = summary {
        sections.push(summary);
    }
    if let Some(list) = alt_title_list(&alt_titles) {
        sections.push(list);
    }
    if sections.is_empty() {
        return Ok(None);
    }
    Ok(Some(sections.join("\n\n")))
}

fn alt_title_list(titles: &[String]) -> Option<String> {
    let mut seen = Vec::new();
    let mut items = Vec::new();
    for title in titles {
        let title = title.trim();
        if title.is_empty() || seen.iter().any(|seen| seen == title) {
            continue;
        }
        seen.push(title.to_owned());
        items.push(format!("- {}", escape_markdown(title)));
    }
    if items.is_empty() {
        return None;
    }
    Some(format!("**Alternative Names:**\n{}", items.join("\n")))
}

fn sort_value(filters: &[FilterChange]) -> &'static str {
    let state = filters
        .iter()
        .find(|change| change.position == SORT_FILTER_POSITION)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(3);
    SORTS.get(state).map_or("views", |(_, value)| *value)
}

#[async_trait]
impl Source for Xiaoaitoon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Arama yaparken sıralama kullanılmaz".to_owned(),
            },
            Filter::Select {
                name: "Sırala".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 3,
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(&format!("{BASE_URL}/manga/?m_orderby=views"))
            .await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(&format!("{BASE_URL}/manga/?m_orderby=latest"))
            .await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            let sort = sort_value(filters);
            return self
                .manga_list(&format!("{BASE_URL}/manga/?m_orderby={sort}"))
                .await;
        }
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        url.query_pairs_mut()
            .append_pair("s", query.trim())
            .append_pair("post_type", "wp-manga");
        self.manga_list(url.as_str()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
        let mut details = Self::details(&doc, &base, &manga.url)?;
        details.initialized = true;
        let chapters = Self::chapters(&doc, &base)?;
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
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        let selector = parse_selector("#pages img.wp-manga-chapter-img")?;
        Ok(doc
            .select(&selector)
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
        let fetched = self.fetch_thumbnail(&self.image_url(page).await?).await?;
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
    fn strips_wordpress_size_suffixes() {
        assert_eq!(
            to_original_size(
                "https://xiaoaitoon.org.tr/wp-content/uploads/2025/07/HL3ixuoagAAoR7T-712x1024.jpeg"
            ),
            "https://xiaoaitoon.org.tr/wp-content/uploads/2025/07/HL3ixuoagAAoR7T.jpeg"
        );
        assert_eq!(
            to_original_size("https://xiaoaitoon.org.tr/a/cover-768x1105.JPG.webp"),
            "https://xiaoaitoon.org.tr/a/cover.JPG"
        );
        assert_eq!(
            to_original_size("https://xiaoaitoon.org.tr/a/cover.jpeg"),
            "https://xiaoaitoon.org.tr/a/cover.jpeg"
        );
    }

    #[test]
    fn reads_the_sort_state_or_the_default() {
        let change = FilterChange {
            position: 1,
            select_state: Some(1),
            ..FilterChange::default()
        };
        assert_eq!(sort_value(&[change]), "new-manga");
        assert_eq!(sort_value(&[]), "views");
        let out_of_range = FilterChange {
            position: 1,
            select_state: Some(9),
            ..FilterChange::default()
        };
        assert_eq!(sort_value(&[out_of_range]), "views");
    }

    #[test]
    fn lists_alternative_names_once() {
        let titles = vec![
            "First".to_owned(),
            " First ".to_owned(),
            "Second [x]".to_owned(),
        ];
        assert_eq!(
            alt_title_list(&titles).as_deref(),
            Some("**Alternative Names:**\n- First\n- Second \\[x\\]")
        );
        assert_eq!(alt_title_list(&[]), None);
    }

    #[test]
    fn info_matches_the_extension() {
        let source = Xiaoaitoon::new("tr", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.info().id, SOURCE_ID);
        assert_eq!(source.info().display_name, "Xiaoaitoon (TR)");
        assert!(source.info().supports_latest);
    }
}
