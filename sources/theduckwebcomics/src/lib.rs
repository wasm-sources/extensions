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

const BASE_URL: &str = "https://www.theduckwebcomics.com";
const SOURCE_ID: i64 = 5_361_143_498_571_709_507;
const NAME: &str = "The Duck Webcomics";
const UPDATE_POSITION: i32 = 5;

const TYPES: &[(&str, &str)] = &[("Comic Strip", "0"), ("Comic Book/Story", "1")];
const TONES: &[(&str, &str)] = &[("Comedy", "0"), ("Drama", "1"), ("Other", "3")];
const STYLES: &[(&str, &str)] = &[
    ("Cartoon", "0"),
    ("American", "1"),
    ("Manga", "2"),
    ("Realism", "3"),
    ("Sprite", "4"),
    ("Sketch", "5"),
    ("Experimental", "6"),
    ("Photographic", "7"),
    ("Stick Figure", "8"),
];
const GENRES: &[(&str, &str)] = &[
    ("Fantasy", "0"),
    ("Parody", "1"),
    ("Real Life", "2"),
    ("Sci-Fi", "4"),
    ("Horror", "5"),
    ("Abstract", "6"),
    ("Adventure", "8"),
    ("Noir", "9"),
    ("Political", "12"),
    ("Spiritual", "13"),
    ("Romance", "14"),
    ("Superhero", "15"),
    ("Western", "16"),
    ("Mystery", "17"),
    ("War", "18"),
    ("Tribute", "19"),
];
const RATINGS: &[(&str, &str)] = &[
    ("Everyone", "E"),
    ("Teen", "T"),
    ("Mature", "M"),
    ("Adult", "A"),
];
const UPDATES: &[(&str, &str)] = &[
    ("Any", ""),
    ("Today", "today"),
    ("Last week", "week"),
    ("Last month", "month"),
];

struct ComicPage {
    id: String,
    title: String,
}

pub struct TheDuckWebcomics {
    info: SourceInfo,
    net: Net,
}

impl TheDuckWebcomics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((document, base))
    }

    fn search_url(page: i32, query: &str, filters: &[FilterChange]) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/search/"))
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("search", query);
            pairs.append_pair("page", &page.to_string());
            for (position, options) in [
                (0, TYPES),
                (1, TONES),
                (2, STYLES),
                (3, GENRES),
                (4, RATINGS),
            ] {
                let checked = checked_labels(filters, position, options.len());
                let param = ["type", "tone", "style", "genre", "rating"]
                    .get(usize::try_from(position).unwrap_or(0))
                    .copied()
                    .unwrap_or_default();
                for (index, (_, value)) in options.iter().enumerate() {
                    if checked.get(index).copied().unwrap_or(false) {
                        pairs.append_pair(param, value);
                    }
                }
            }
            let last_update = update_value(filters);
            pairs.append_pair("last_update", &last_update);
        }
        Ok(url.to_string())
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn is_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "br" | "address"
            | "article"
            | "aside"
            | "blockquote"
            | "canvas"
            | "caption"
            | "center"
            | "dd"
            | "details"
            | "dir"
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
            | "menu"
            | "nav"
            | "noscript"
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

fn append_normalised_text(out: &mut String, element: ElementRef<'_>) {
    for child in element.children() {
        match child.value() {
            Node::Text(text) => {
                let collapsed: String = text.text.split_whitespace().collect::<Vec<_>>().join(" ");
                if collapsed.is_empty() {
                    continue;
                }
                if !out.is_empty()
                    && !out.ends_with(' ')
                    && text.text.starts_with(char::is_whitespace)
                {
                    out.push(' ');
                }
                out.push_str(&collapsed);
                if text.text.ends_with(char::is_whitespace) {
                    out.push(' ');
                }
            }
            Node::Element(value) => {
                if is_block_tag(value.name()) && !out.is_empty() && !out.ends_with(' ') {
                    out.push(' ');
                }
                if let Some(child_element) = ElementRef::wrap(child) {
                    append_normalised_text(out, child_element);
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

fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut out = String::new();
    append_normalised_text(&mut out, element);
    out.trim().to_owned()
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    let Some(value) = element
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return String::new();
    };
    if Url::parse(value).is_ok() {
        return value.to_owned();
    }
    if let Some(rest) = value.strip_prefix("//") {
        return format!("{}://{rest}", base.scheme());
    }
    if value.starts_with('/') {
        let port = base
            .port()
            .map_or_else(String::new, |port| format!(":{port}"));
        return format!(
            "{}://{}{port}{value}",
            base.scheme(),
            base.host_str().unwrap_or_default()
        );
    }
    base.join(value).map_or_else(|_| String::new(), Into::into)
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            out
        },
    )
}

fn checked_labels(filters: &[FilterChange], position: i32, count: usize) -> Vec<bool> {
    let mut checked = vec![false; count];
    for change in filters {
        if change.position != position {
            continue;
        }
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        let Some(index) = usize::try_from(inner.position).ok() else {
            continue;
        };
        if let Some(slot) = checked.get_mut(index)
            && let Some(state) = inner.check_box_state
        {
            *slot = state;
        }
    }
    checked
}

fn update_value(filters: &[FilterChange]) -> String {
    let index = filters
        .iter()
        .find(|change| change.position == UPDATE_POSITION)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    UPDATES
        .get(index)
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

fn parse_manga_list(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let mut mangas = Vec::new();
    for element in document.select(&selector(".breadcrumb ~ div[style]")?) {
        let title = element
            .select(&selector(".size24")?)
            .next()
            .ok_or_else(|| SourceError::Other("Title element not found".to_owned()))?;
        let genre = element
            .select(&selector(".size10")?)
            .next()
            .map(jsoup_text)
            .map(|text| text.split(',').next().unwrap_or_default().to_owned());
        let description = element
            .select(&selector(".comicdescparagraphs")?)
            .next()
            .map(jsoup_text);
        let thumbnail_url = element
            .select(&selector("img")?)
            .next()
            .map(|image| abs_url(base, image, "src"));
        let author = element.select(&selector(".size18")?).next().map(jsoup_text);
        mangas.push(SManga {
            title: Some(jsoup_text(title)),
            url: strip_domain(&abs_url(base, title, "href")),
            genre,
            description,
            thumbnail_url,
            artist: author.clone(),
            author,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: document.select(&selector("a.next")?).next().is_some(),
    })
}

fn page_image(document: &Html, base: &Url) -> Result<String, SourceError> {
    document
        .select(&selector(".page-image")?)
        .next()
        .map(|image| abs_url(base, image, "src"))
        .ok_or_else(|| SourceError::Other("Page image not found".to_owned()))
}

fn chapters(document: &Html) -> Result<Vec<Vec<ComicPage>>, SourceError> {
    let mut groups: Vec<Vec<ComicPage>> = Vec::new();
    let options: Vec<ElementRef<'_>> = document
        .select(&selector("#page_dropdown > option")?)
        .collect();
    for option in options.into_iter().rev() {
        let text = jsoup_text(option);
        if !text.starts_with('-') || groups.is_empty() {
            groups.push(Vec::new());
        }
        let title = text.strip_prefix("- ").unwrap_or(&text).to_owned();
        if let Some(group) = groups.last_mut() {
            group.push(ComicPage {
                id: option.attr("value").unwrap_or_default().to_owned(),
                title,
            });
        }
    }
    let last = groups.pop();
    let mut out = groups;
    if let Some(last) = last {
        for page in last {
            out.push(vec![ComicPage {
                id: page.id,
                title: page.title,
            }]);
        }
    }
    Ok(out)
}

fn chapter_list(document: &Html, manga_url: &str) -> Result<Vec<SChapter>, SourceError> {
    let mut list: Vec<SChapter> = chapters(document)?
        .iter()
        .enumerate()
        .filter_map(|(index, pages)| {
            let first = pages.first()?;
            Some(SChapter {
                chapter_number: {
                    #[expect(
                        clippy::as_conversions,
                        clippy::cast_precision_loss,
                        reason = "SChapter.chapter_number is f32 (ADR-010)"
                    )]
                    let number = index as f32 + 1.0;
                    number
                },
                name: first.title.clone(),
                url: format!("{manga_url}{}/", first.id),
                ..SChapter::default()
            })
        })
        .collect();
    list.reverse();
    Ok(list)
}

#[async_trait]
impl Source for TheDuckWebcomics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            label_group("Type of comic", TYPES),
            label_group("Tone", TONES),
            label_group("Art style", STYLES),
            label_group("Genre", GENRES),
            label_group("Rating", RATINGS),
            Filter::Select {
                name: "Last update".to_owned(),
                values: UPDATES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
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
        let (document, base) = self
            .get_doc(&format!("{BASE_URL}/search/?page={page}"))
            .await?;
        parse_manga_list(&document, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (document, base) = self
            .get_doc(&format!("{BASE_URL}/search/?page={page}&last_update=today"))
            .await?;
        parse_manga_list(&document, &base)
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
            return Err(SourceError::Other(
                "getMangaByUrl not implemented".to_owned(),
            ));
        }
        let (document, base) = self
            .get_doc(&Self::search_url(page, query, filters)?)
            .await?;
        parse_manga_list(&document, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut details = manga;
        details.initialized = true;
        let chapter_list = if fetch_chapters {
            let (document, _base) = self.get_doc(&Self::manga_url(&details)).await?;
            if let Some(warning) = document
                .select(&selector(".yellow-box > .paranomargin")?)
                .next()
            {
                return Err(SourceError::Other(format!(
                    "java.lang.IllegalStateException: {}",
                    jsoup_text(warning)
                )));
            }
            chapter_list(&document, &details.url)?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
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
        let chapter_url = Self::chapter_url(chapter);
        let (document, base) = self.get_doc(&chapter_url).await?;
        let parsed = Url::parse(&chapter_url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let segments: Vec<&str> = parsed.path_segments().into_iter().flatten().collect();
        let (Some(comic), Some(id)) = (segments.first(), segments.get(1)) else {
            return Err(SourceError::Other("invalid chapter url".to_owned()));
        };
        let Some(pages) = chapters(&document)?
            .into_iter()
            .find(|pages| pages.first().is_some_and(|page| page.id == *id))
        else {
            return Ok(vec![Page {
                index: 0,
                url: String::new(),
                image_url: Some(page_image(&document, &base)?),
                music_key: None,
            }]);
        };
        let mut out = Vec::new();
        for (index, page) in pages.iter().enumerate() {
            if index == 0 {
                out.push(Page {
                    index: 0,
                    url: String::new(),
                    image_url: Some(page_image(&document, &base)?),
                    music_key: None,
                });
            } else {
                out.push(Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: format!("{BASE_URL}/{comic}/{}/", page.id),
                    image_url: None,
                    music_key: None,
                });
            }
        }
        Ok(out)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        if page.url.is_empty()
            && let Some(url) = page.image_url.clone().filter(|url| !url.is_empty())
        {
            return Ok(url);
        }
        let (document, base) = self.get_doc(&page.url).await?;
        page_image(&document, &base)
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

fn label_group(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_urls_add_the_filters_in_order() -> Result<(), SourceError> {
        assert_eq!(
            TheDuckWebcomics::search_url(1, "", &[])?,
            "https://www.theduckwebcomics.com/search/?search=&page=1&last_update="
        );
        let update = FilterChange {
            position: UPDATE_POSITION,
            select_state: Some(2),
            ..FilterChange::default()
        };
        assert_eq!(
            TheDuckWebcomics::search_url(1, "love", &[update])?,
            "https://www.theduckwebcomics.com/search/?search=love&page=1&last_update=week"
        );
        Ok(())
    }

    #[test]
    fn checked_labels_follow_the_group_changes() {
        let change = FilterChange {
            position: 3,
            group_change: Some(Box::new(FilterChange {
                position: 7,
                check_box_state: Some(true),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        let checked = checked_labels(&[change], 3, GENRES.len());
        assert!(*checked.get(7).unwrap());
        assert_eq!(checked.iter().filter(|flag| **flag).count(), 1);
        assert_eq!(update_value(&[]), "");
    }

    #[test]
    fn chapter_groups_split_on_dashes() -> Result<(), SourceError> {
        let document = Html::parse_document(
            r#"<select id="page_dropdown">
                <option value="1">Chapter 1</option>
                <option value="2">- Page 2</option>
                <option value="3">- Page 3</option>
                <option value="4">Chapter 2</option>
                <option value="5">- Page 2</option>
            </select>"#,
        );
        let groups = chapters(&document)?;
        assert_eq!(groups.len(), 3);
        assert_eq!(
            groups.first().expect("expected test fixture entry").len(),
            1
        );
        assert_eq!(groups.get(1).expect("expected test fixture entry").len(), 3);
        assert_eq!(groups.get(2).expect("expected test fixture entry").len(), 1);
        assert_eq!(
            groups
                .get(2)
                .expect("expected test fixture entry")
                .first()
                .expect("expected test fixture entry")
                .id,
            "1"
        );
        let list = chapter_list(&document, "/Familiar/")?;
        assert_eq!(
            list.first().expect("expected test fixture entry").name,
            "Chapter 1"
        );
        assert_eq!(
            list.first().expect("expected test fixture entry").url,
            "/Familiar/1/"
        );
        assert_eq!(
            list.first()
                .expect("expected test fixture entry")
                .chapter_number,
            3.0
        );
        Ok(())
    }
}
