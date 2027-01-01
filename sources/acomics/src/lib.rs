#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://acomics.ru";
const SOURCE_ID: i64 = 1_396_426_423_555_611_180;
const AGE_COOKIE: &str = "ageRestrict=18";
const FILTER_FETCH_HINT: &str = "Нажмите «Сбросить», чтобы загрузить фильтры";
const SHORT_QUERY: &str =
    "Запрос должен содержать не менее 3-х символов / The query must contain at least 3 characters";

const SECTIONS: &[(&str, &str); 3] = &[
    ("Песочница", "sandbox"),
    ("Каталог", "comics"),
    ("Рекомендуемые", "featured"),
];
const SECTIONS_DEFAULT: usize = 1;

const SORT_VALUES: &[&str] = &["last_update", "subscr_count", "issue_count", "serial_name"];
const SORT_DEFAULT: usize = 1;
const TYPE_VALUES: &[&str; 3] = &["orig", "trans", "0"];
const TYPE_DEFAULT: usize = 2;
const PUBLICATION_VALUES: &[&str; 3] = &["no", "yes", "0"];
const PUBLICATION_DEFAULT: usize = 2;
const SUBSCRIPTION_VALUES: &[&str; 3] = &["yes", "no", "0"];
const SUBSCRIPTION_DEFAULT: usize = 2;
const RATINGS: &[(&str, &str)] = &[
    ("NR", "1"),
    ("G", "2"),
    ("PG", "3"),
    ("PG-13", "4"),
    ("R", "5"),
    ("NC-17", "6"),
];
const RATING_SELECTED: usize = 5;
const CATEGORY_VALUES: &[&str] = &[
    "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15",
];
const MIN_PAGES_DEFAULT: &str = "2";
const PAGE_SIZE: i32 = 10;

fn rating_values() -> Vec<&'static str> {
    RATINGS.iter().map(|(_, value)| *value).collect()
}

fn default_ratings() -> Vec<&'static str> {
    RATINGS
        .iter()
        .take(RATING_SELECTED)
        .map(|(_, value)| *value)
        .collect()
}

pub struct AComics {
    info: SourceInfo,
    net: Net,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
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
            Node::Element(element) if element.name() == "br" => Some(" "),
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

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(sel) = Selector::parse("base[href]")
        && let Some(el) = doc.select(&sel).next()
        && let Some(href) = el.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn without_domain(raw: &str) -> String {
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

fn request(url: String) -> Request {
    Request::get(url).header("Cookie", AGE_COOKIE)
}

fn selected_state(changes: &[FilterChange], position: i32, default: usize) -> usize {
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(default)
}

fn checked_group(
    changes: &[FilterChange],
    position: i32,
    options: &[&str],
    default: &[bool],
) -> Vec<String> {
    let mut state = default.to_vec();
    state.resize(options.len(), false);
    for change in changes.iter().filter(|change| change.position == position) {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(checked) = inner.check_box_state
            && let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = state.get_mut(index)
        {
            *slot = checked;
        }
    }
    options
        .iter()
        .zip(state)
        .filter_map(|(value, checked)| checked.then_some((*value).to_owned()))
        .collect()
}

fn rating_defaults() -> Vec<bool> {
    (0..RATINGS.len())
        .map(|index| index < RATING_SELECTED)
        .collect()
}

fn text_state(changes: &[FilterChange], default: &str) -> String {
    changes
        .iter()
        .rev()
        .find_map(|change| change.text_state.clone())
        .unwrap_or_else(|| default.to_owned())
}

impl AComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "AComics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("AComics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(request(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn catalog(
        &self,
        sort_by: &str,
        page: i32,
        query: Option<&str>,
        filters: Option<&[FilterChange]>,
    ) -> Result<MangasPage, SourceError> {
        let url = build_catalog_url(sort_by, page, query, filters)?;
        let (doc, base) = self.get_doc(url).await?;
        parse_catalog(&doc, &base)
    }
}

fn build_catalog_url(
    sort_by: &str,
    page: i32,
    query: Option<&str>,
    filters: Option<&[FilterChange]>,
) -> Result<String, SourceError> {
    let search = query.filter(|query| !query.trim().is_empty());
    let mut url = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|()| SourceError::Other("invalid base url".to_owned()))?;
        if let Some(query) = search {
            if query.chars().count() < 3 {
                return Err(SourceError::Other(SHORT_QUERY.to_owned()));
            }
            segments.push("search");
        } else {
            let section = filters.map_or(
                SECTIONS
                    .get(SECTIONS_DEFAULT)
                    .ok_or_else(|| SourceError::Other("invalid SECTIONS index".to_owned()))?
                    .1,
                |changes| {
                    SECTIONS
                        .get(selected_state(changes, 0, SECTIONS_DEFAULT))
                        .map_or(SECTIONS[SECTIONS_DEFAULT].1, |(_, value)| *value)
                },
            );
            segments.push(section);
        }
    }
    {
        let mut pairs = url.query_pairs_mut();
        if let Some(query) = search {
            pairs.append_pair("keyword", query);
        } else if let Some(changes) = filters {
            append_filter_pairs(&mut pairs, sort_by, changes);
        } else {
            append_default_pairs(&mut pairs, sort_by);
        }
        if page > 1 {
            pairs.append_pair("skip", &((page - 1) * PAGE_SIZE).to_string());
        }
    }
    Ok(url.to_string())
}

fn append_filter_pairs(
    pairs: &mut url::form_urlencoded::Serializer<'_, url::UrlQuery<'_>>,
    sort_by: &str,
    changes: &[FilterChange],
) {
    let sort = SORT_VALUES
        .get(selected_state(changes, 1, SORT_DEFAULT))
        .copied()
        .unwrap_or(sort_by);
    pairs.append_pair("sort", sort);
    for genre in checked_group(changes, 2, CATEGORY_VALUES, &[]) {
        pairs.append_pair("categories[]", &genre);
    }
    for rating in checked_group(changes, 3, &rating_values(), &rating_defaults()) {
        pairs.append_pair("ratings[]", &rating);
    }
    if let Some(kind) = TYPE_VALUES
        .get(selected_state(changes, 4, TYPE_DEFAULT))
        .copied()
    {
        pairs.append_pair("type", kind);
    }
    if let Some(value) = PUBLICATION_VALUES
        .get(selected_state(changes, 5, PUBLICATION_DEFAULT))
        .copied()
    {
        pairs.append_pair("updatable", value);
    }
    if let Some(value) = SUBSCRIPTION_VALUES
        .get(selected_state(changes, 6, SUBSCRIPTION_DEFAULT))
        .copied()
    {
        pairs.append_pair("subscribe", value);
    }
    pairs.append_pair("issue_count", &min_pages(changes));
}

fn append_default_pairs(
    pairs: &mut url::form_urlencoded::Serializer<'_, url::UrlQuery<'_>>,
    sort_by: &str,
) {
    pairs.append_pair("sort", sort_by);
    for rating in &default_ratings() {
        pairs.append_pair("ratings[]", rating);
    }
    for (key, value) in [
        ("type", TYPE_VALUES[TYPE_DEFAULT]),
        ("updatable", PUBLICATION_VALUES[PUBLICATION_DEFAULT]),
        ("subscribe", SUBSCRIPTION_VALUES[SUBSCRIPTION_DEFAULT]),
        ("issue_count", MIN_PAGES_DEFAULT),
    ] {
        pairs.append_pair(key, value);
    }
}

fn min_pages(changes: &[FilterChange]) -> String {
    let raw = text_state(changes, MIN_PAGES_DEFAULT);
    raw.parse::<i64>().map_or_else(
        |_| MIN_PAGES_DEFAULT.to_owned(),
        |value| value.clamp(0, 9999).to_string(),
    )
}

fn parse_catalog(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let cards = selector("section.serial-card")?;
    let image_sel = selector("a > img")?;
    let title_sel = selector("h2 > a")?;
    let mut mangas = Vec::new();
    for card in doc.select(&cards) {
        let title = card
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("Missing h2 > a".to_owned()))?;
        let href = title.attr("href").unwrap_or_default();
        mangas.push(SManga {
            url: without_domain(&format!("{BASE_URL}{href}/about")),
            title: Some(jsoup_text(title)),
            thumbnail_url: card
                .select(&image_sel)
                .next()
                .map(|img| abs_url(base, img, "data-real-src")),
            ..SManga::default()
        });
    }
    let has_next_page = doc.select(&selector("a.infinite-scroll")?).next().is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn chapter_count(doc: &Html) -> Result<i64, SourceError> {
    let paragraphs = selector("p")?;
    let bold = selector("b")?;
    let paragraph = doc
        .select(&paragraphs)
        .find(|paragraph| {
            paragraph
                .select(&bold)
                .any(|bold| jsoup_text(bold).contains("Количество выпусков:"))
        })
        .ok_or_else(|| SourceError::Other("Missing chapter count".to_owned()))?;
    own_text(paragraph)
        .parse::<i64>()
        .map_err(|error| SourceError::Other(error.to_string()))
}

fn parse_details(doc: &Html, manga_url: &str) -> Result<(SManga, Vec<SChapter>), SourceError> {
    let article = doc
        .select(&selector("article.common-article")?)
        .next()
        .ok_or_else(|| SourceError::Other("Missing article.common-article".to_owned()))?;
    let mut manga = SManga::default();
    if let Some(title) = article
        .select(&selector(".page-header-with-menu h1")?)
        .next()
    {
        manga.title = Some(jsoup_text(title));
    }
    manga.genre = Some(
        article
            .select(&selector("p.serial-about-badges a.category")?)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", "),
    );
    manga.author = Some(article_authors(article)?);
    manga.description = article
        .select(&selector("section.serial-about-text")?)
        .next()
        .map(jsoup_text);
    manga.status = if article
        .select(&selector("p.serial-about-badges span.completed")?)
        .next()
        .is_some()
    {
        2
    } else {
        1
    };

    let count = chapter_count(doc)?;
    let comic_path = manga_url
        .split_once("/about")
        .map_or(manga_url, |(prefix, _)| prefix);
    let chapters = (1..=count)
        .rev()
        .map(|number| SChapter {
            url: without_domain(&format!("{comic_path}/{number}")),
            #[expect(
                clippy::as_conversions,
                clippy::cast_precision_loss,
                reason = "SChapter.chapter_number is f32 (ADR-010)"
            )]
            chapter_number: number as f32,
            name: number.to_string(),
            ..SChapter::default()
        })
        .collect();
    Ok((manga, chapters))
}

fn article_authors(article: ElementRef<'_>) -> Result<String, SourceError> {
    let paragraphs = selector("p")?;
    let links = selector("a")?;
    let mut authors = Vec::new();
    for paragraph in article.select(&paragraphs) {
        let is_authors = paragraph
            .value()
            .classes()
            .any(|class| class == "serial-about-authors");
        if is_authors {
            for link in paragraph.select(&links) {
                authors.push(own_text(link));
            }
        } else if jsoup_text(paragraph).contains("Автор оригинала") {
            authors.push(own_text(paragraph));
        }
    }
    Ok(authors.join(", "))
}

#[async_trait]
impl Source for AComics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Разделы поиска".to_owned(),
                values: SECTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: i32::try_from(SECTIONS_DEFAULT).unwrap_or(0),
            },
            Filter::Text {
                name: "Минимум страниц".to_owned(),
                default: MIN_PAGES_DEFAULT.to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_FETCH_HINT.to_owned(),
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
        self.catalog("subscr_count", page, None, None).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.catalog("last_update", page, None, None).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.catalog("subscr_count", page, Some(query), Some(filters))
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_url = format!("{BASE_URL}{}", manga.url);
        let (doc, _base) = self.get_doc(manga_url.clone()).await?;
        let (mut details, chapters) = parse_details(&doc, &manga_url)?;
        details.initialized = true;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        let image = doc
            .select(&selector("img.issue")?)
            .next()
            .map(|img| abs_url(&base, img, "src"));
        let image = image.ok_or_else(|| SourceError::Other("Missing img.issue".to_owned()))?;
        Ok(vec![Page {
            index: 0,
            url: String::new(),
            image_url: Some(image),
            music_key: None,
        }])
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self.net.send(request(url)).await?.success()?.into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(request(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn html(text: &str) -> Html {
        Html::parse_document(text)
    }

    #[test]
    fn builds_cover_urls_from_catalog_cards() {
        let doc = html(
            r#"<section class="serial-card"><a href="/~x"><img data-real-src="/upload/b/b1.jpg"></a><h2><a href="/~x">Title</a></h2></section>"#,
        );
        let base = Url::parse("https://acomics.ru/").expect("base");
        let page = parse_catalog(&doc, &base).expect("catalog");
        assert_eq!(page.mangas.len(), 1);
        assert_eq!(page.mangas.first().unwrap().url, "/~x/about");
        assert_eq!(page.mangas.first().unwrap().title.as_deref(), Some("Title"));
        assert_eq!(
            page.mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://acomics.ru/upload/b/b1.jpg")
        );
        assert!(!page.has_next_page);
    }

    #[test]
    fn detects_infinite_scroll_pagination() {
        let doc = html(r#"<a class="infinite-scroll" href="/comics?skip=10"></a>"#);
        let base = Url::parse("https://acomics.ru/").expect("base");
        assert!(parse_catalog(&doc, &base).expect("catalog").has_next_page);
    }

    #[test]
    fn reads_chapter_counts_from_the_bold_label() {
        let doc = html("<p><b>Количество выпусков:</b> 1240</p>");
        assert_eq!(chapter_count(&doc).expect("count"), 1240);
        assert!(chapter_count(&html("<p>nothing</p>")).is_err());
    }

    #[test]
    fn owns_text_without_child_markup() {
        let doc = html("<p><b>Автор оригинала:</b> Ada Lovelace</p>");
        let paragraph = doc
            .select(&selector("p").expect("selector"))
            .next()
            .expect("paragraph");
        assert_eq!(own_text(paragraph), "Ada Lovelace");
    }

    #[test]
    fn keeps_directory_order_when_reading_authors() {
        let doc = html(
            r#"<article><p><b>Автор оригинала:</b> Ada</p><p class="serial-about-authors"><b>Переводчики:</b> <a href="/-b">Bob</a> <a href="/-c">Cid</a></p></article>"#,
        );
        let article = doc
            .select(&selector("article").expect("selector"))
            .next()
            .expect("article");
        assert_eq!(article_authors(article).expect("authors"), "Ada, Bob, Cid");
    }

    #[test]
    fn coerces_minimum_pages() {
        let change = |text: &str| FilterChange {
            text_state: Some(text.to_owned()),
            ..FilterChange::default()
        };
        assert_eq!(min_pages(&[change("5")]), "5");
        assert_eq!(min_pages(&[change("50000")]), "9999");
        assert_eq!(min_pages(&[change("-3")]), "0");
        assert_eq!(min_pages(&[change("x")]), "2");
        assert_eq!(min_pages(&[]), "2");
    }

    #[test]
    fn reads_checked_group_values() {
        let change = FilterChange {
            position: 3,
            group_change: Some(Box::new(FilterChange {
                position: 5,
                check_box_state: Some(true),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        let values = checked_group(&[change], 3, &rating_values(), &rating_defaults());
        assert_eq!(values, vec!["1", "2", "3", "4", "5", "6"]);
    }
}
