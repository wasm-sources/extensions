mod html;
mod markdown;
mod pages;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;
use url::form_urlencoded;

use crate::html::{
    abs_url, document_info, jsoup_text, largest_image, next_element_sibling, own_text,
    parse_selector, strip_domain,
};
use crate::markdown::{escape_markdown, to_markdown};
use crate::pages::decode_pages;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://rinkocomics.com";
const SOURCE_ID: i64 = 4_915_548_839_286_527_736;
const SOURCE_NAME: &str = "Rinko Comics";
const AJAX_PATH: &str = "/wp-admin/admin-ajax.php";
const PREF_HIDE_LOCKED: &str = "hide_paid_chapters";
const LOCK_PREFIX: &str = "🔒 ";
const ZONE_OFFSET_SECONDS: i32 = 7 * 3600;

const SORTS: &[(&str, &str); 4] = &[
    ("Most viewed", "views"),
    ("Latest update", "updated"),
    ("Newest series", "new"),
    ("A-Z", "az"),
];
const STATUSES: &[(&str, &str)] = &[
    ("Any", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("Season end", "season_end"),
    ("Dropped", "dropped"),
];

pub struct Rinkocomics {
    info: SourceInfo,
    net: Net,
    hide_locked: Mutex<bool>,
    genres: Mutex<Option<Vec<(String, String)>>>,
}

impl Rinkocomics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: SOURCE_ID,
            name: SOURCE_NAME.to_owned(),
            lang: lang.to_owned(),
            supports_latest: true,
            is_configurable: true,
            display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
            base_url: Some(BASE_URL.to_owned()),
            home_url: Some(BASE_URL.to_owned()),
        };
        Self {
            info,
            net,
            hide_locked: Mutex::new(true),
            genres: Mutex::new(None),
        }
    }

    fn hide_locked(&self) -> bool {
        self.hide_locked.lock().is_ok_and(|guard| *guard)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(PREF_HIDE_LOCKED.to_owned()),
            title: Some("Hide paid chapters".to_owned()),
            summary: Some("Hide locked/paid chapters from the list.".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.hide_locked()),
            default: true,
        }]
    }

    fn comics_url(page: i32) -> String {
        if page > 1 {
            format!("{BASE_URL}/comic/page/{page}/")
        } else {
            format!("{BASE_URL}/comic/")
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
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((doc, base))
    }

    fn parse_comics_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
        let card_selector = parse_selector("#cwBrowse ul > li > a")?;
        let img_selector = parse_selector("img")?;
        let mut mangas = Vec::new();
        for card in doc.select(&card_selector) {
            let title = direct_child_spans(card)
                .nth(1)
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
            mangas.push(SManga {
                url: strip_domain(&abs_url(base, card, "href")),
                title: Some(title),
                thumbnail_url: card.select(&img_selector).next().and_then(largest_image),
                ..SManga::default()
            });
        }
        let next_selector = parse_selector("nav[aria-label=Pages] a.next")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_selector).next().is_some(),
        })
    }

    async fn browse(&self, page: i32, sort: &str) -> Result<MangasPage, SourceError> {
        let url = format!("{}?sort={sort}", Self::comics_url(page));
        let (doc, base) = self.get_doc(&url).await?;
        Self::parse_comics_page(&doc, &base)
    }

    fn parse_manga_details(doc: &Html) -> Result<SManga, SourceError> {
        let title_selector = parse_selector("main h1")?;
        let title = doc
            .select(&title_selector)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let cover_selector = parse_selector("main aside img")?;
        let thumbnail_url = doc.select(&cover_selector).next().and_then(largest_image);
        let genre_selector = parse_selector("main a[href*=\"/comics_genres/\"]")?;
        let mut genres: Vec<String> = Vec::new();
        if let Some(kind) = document_info(doc, "Type")? {
            genres.push(kind);
        }
        for genre in doc.select(&genre_selector) {
            genres.push(jsoup_text(genre));
        }
        let alt_titles = doc
            .select(&parse_selector("main p")?)
            .find(|paragraph| has_alt_titles_span(*paragraph))
            .map(own_text)
            .map_or_else(Vec::new, |text| {
                text.split(" · ")
                    .map(str::trim)
                    .filter(|title| !title.is_empty())
                    .map(str::to_owned)
                    .collect()
            });
        let synopsis = doc
            .select(&parse_selector("#cwSynopsis")?)
            .next()
            .map(to_markdown);
        Ok(SManga {
            url: String::new(),
            title: Some(title),
            thumbnail_url,
            description: build_description(synopsis, &alt_titles),
            alt_titles,
            genre: Some(genres.join(", ")),
            status: parse_status(document_info(doc, "Status")?.as_deref()),
            ..SManga::default()
        })
    }

    async fn fetch_manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_url = Self::manga_url(&manga);
        let response = self
            .net
            .send(Request::get(manga_url.as_str()))
            .await?
            .success()?;
        let text = response.text();
        let (updated, plan) = {
            let doc = Html::parse_document(&text);
            let mut updated = Self::parse_manga_details(&doc)?;
            updated.url = manga.url;
            updated.initialized = true;
            let plan = if fetch_chapters {
                Some(Self::chapter_plan(&doc, self.hide_locked())?)
            } else {
                None
            };
            (updated, plan)
        };
        let chapters = match plan {
            Some(plan) => self.execute_plan(plan, &manga_url).await?,
            None => chapters,
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters,
            related: None,
        })
    }

    fn chapter_plan(doc: &Html, hide_locked: bool) -> Result<ChapterPlan, SourceError> {
        let items = parse_selector("#cwChapters a.chapter-item")?;
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        let first = parse_chapter_elements(
            doc.select(&items).collect::<Vec<_>>().as_slice(),
            &base,
            hide_locked,
        )?;
        let mut plan = ChapterPlan {
            first,
            more: None,
            hide_locked,
        };
        let more_selector = parse_selector("#cwMoreChapters")?;
        let Some(more) = doc.select(&more_selector).next() else {
            return Ok(plan);
        };
        let comic_id = more.attr("data-comic-id").unwrap_or_default().to_owned();
        let page_size = more
            .attr("data-offset")
            .and_then(|offset| offset.parse::<i32>().ok())
            .ok_or_else(|| SourceError::Other("missing chapter offset".to_owned()))?;
        let total = document_info(doc, "Chapters")?
            .and_then(|total| total.parse::<i32>().ok())
            .ok_or_else(|| SourceError::Other("missing chapter count".to_owned()))?;
        let nonce = doc
            .select(&parse_selector("script#comicworld-loadmore-js-extra")?)
            .next()
            .map(|script| script.text().collect::<String>())
            .and_then(|data| nonce_of(&data))
            .ok_or_else(|| SourceError::Other("missing ajax nonce".to_owned()))?;
        plan.more = Some(MoreChapters {
            comic_id,
            page_size,
            total,
            nonce,
        });
        Ok(plan)
    }

    async fn execute_plan(
        &self,
        plan: ChapterPlan,
        manga_url: &str,
    ) -> Result<Vec<SChapter>, SourceError> {
        let Some(more) = plan.more else {
            return Ok(plan.first);
        };
        let mut chapters = plan.first;
        let mut offset = more.page_size;
        while offset < more.total {
            chapters.extend(
                self.fetch_more_chapters(
                    manga_url,
                    &more.comic_id,
                    offset,
                    &more.nonce,
                    plan.hide_locked,
                )
                .await?,
            );
            offset += more.page_size;
        }
        Ok(chapters)
    }

    async fn fetch_more_chapters(
        &self,
        manga_url: &str,
        comic_id: &str,
        offset: i32,
        nonce: &str,
        hide_locked: bool,
    ) -> Result<Vec<SChapter>, SourceError> {
        let body: String = form_urlencoded::Serializer::new(String::new())
            .extend_pairs([
                ("action", "load_more_chapters"),
                ("nonce", nonce),
                ("comic_id", comic_id),
                ("offset", &offset.to_string()),
                ("order", "desc"),
                ("ui", "v2"),
            ])
            .finish();
        let request = Request::post(format!("{BASE_URL}{AJAX_PATH}"), body.into_bytes())
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Referer", manga_url);
        let response = self.net.send(request).await?.success()?;
        let payload: AjaxResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid ajax json: {error}")))?;
        let fragment = Html::parse_fragment(&payload.data.html);
        let items = parse_selector("a.chapter-item")?;
        let base = Url::parse(manga_url)
            .map_err(|error| SourceError::Other(format!("invalid manga url: {error}")))?;
        parse_chapter_elements(
            fragment.select(&items).collect::<Vec<_>>().as_slice(),
            &base,
            hide_locked,
        )
    }

    async fn load_genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(genres);
        }
        let (doc, _base) = self.get_doc(&Self::comics_url(1)).await?;
        let input_selector = parse_selector("#cwBrowse input[name='genres[]']")?;
        let mut genres = Vec::new();
        for input in doc.select(&input_selector) {
            let Some(label) = next_element_sibling(input) else {
                continue;
            };
            genres.push((
                jsoup_text(label),
                input.attr("value").unwrap_or_default().to_owned(),
            ));
        }
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres.clone());
        }
        Ok(genres)
    }

    fn cached_genres(&self) -> Option<Vec<(String, String)>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    fn build_filters(genres: Option<&[(String, String)]>) -> Vec<Filter> {
        let mut filters = vec![
            Filter::Select {
                name: "Sort by".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ];
        if let Some(genres) = genres {
            filters.push(Filter::Group {
                name: "Genres".to_owned(),
                filters: genres
                    .iter()
                    .map(|(label, _)| Filter::CheckBox {
                        name: label.clone(),
                        default: false,
                    })
                    .collect(),
            });
            return filters;
        }
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        });
        filters
    }

    fn build_search_url(
        page: i32,
        query: &str,
        filters: &[FilterChange],
        genres: Option<&[(String, String)]>,
    ) -> String {
        let mut url = Self::comics_url(page);
        let mut sort = SORTS[0].1;
        let mut status = "";
        let mut selected: Vec<&str> = Vec::new();
        for change in filters {
            match change.position {
                0 => {
                    if let Some(index) = change
                        .select_state
                        .and_then(|value| usize::try_from(value).ok())
                        && let Some((_, value)) = SORTS.get(index)
                    {
                        sort = value;
                    }
                }
                1 => {
                    if let Some(index) = change
                        .select_state
                        .and_then(|value| usize::try_from(value).ok())
                        && let Some((_, value)) = STATUSES.get(index)
                    {
                        status = value;
                    }
                }
                2 => {
                    if let Some(inner) = change.group_change.as_deref()
                        && inner.check_box_state == Some(true)
                        && let Ok(index) = usize::try_from(inner.position)
                        && let Some((_, slug)) = genres.and_then(|genres| genres.get(index))
                    {
                        selected.push(slug);
                    }
                }
                _ => {}
            }
        }
        url.push('?');
        if !query.is_empty() {
            url.push_str("q=");
            url.push_str(&encode_component(query));
            url.push('&');
        }
        url.push_str("sort=");
        url.push_str(sort);
        if !status.is_empty() {
            url.push_str("&status=");
            url.push_str(status);
        }
        for slug in selected {
            url.push_str("&genres[]=");
            url.push_str(&encode_component(slug));
        }
        url
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != base_host().as_deref() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        let Some(slug) = segments.get(1).filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let manga_url = match segments.first().copied() {
            Some("comic") => format!("{BASE_URL}/comic/{slug}/"),
            Some("chapter") => {
                let (doc, base) = self.get_doc(url.as_str()).await?;
                let link_selector = parse_selector("main a[href*=\"/comic/\"]")?;
                let link = doc
                    .select(&link_selector)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing comic link".to_owned()))?;
                abs_url(&base, link, "href")
            }
            _ => return Ok(None),
        };
        let manga = SManga {
            url: strip_domain(&manga_url),
            ..SManga::default()
        };
        let update = self.fetch_manga_update(manga, Vec::new(), false).await?;
        Ok(Some(update.manga))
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

struct ChapterPlan {
    first: Vec<SChapter>,
    more: Option<MoreChapters>,
    hide_locked: bool,
}

struct MoreChapters {
    comic_id: String,
    page_size: i32,
    total: i32,
    nonce: String,
}

#[derive(Deserialize)]
struct AjaxResponse {
    data: AjaxData,
}

#[derive(Deserialize)]
struct AjaxData {
    html: String,
}

fn direct_child_spans(card: ElementRef<'_>) -> impl Iterator<Item = ElementRef<'_>> {
    card.children()
        .filter_map(ElementRef::wrap)
        .filter(|child| child.value().name() == "span")
}

fn has_alt_titles_span(paragraph: ElementRef<'_>) -> bool {
    direct_child_spans(paragraph)
        .any(|span| own_text(span).to_lowercase().contains("also known as"))
}

fn nonce_of(data: &str) -> Option<String> {
    let marker = "\"nonce\":\"";
    let start = data.find(marker)? + marker.len();
    let rest = &data[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_owned())
}

fn build_description(synopsis: Option<String>, alt_titles: &[String]) -> Option<String> {
    let mut sections: Vec<String> = Vec::new();
    if let Some(text) = synopsis.filter(|text| !text.trim().is_empty()) {
        sections.push(text);
    }
    let mut titles: Vec<String> = Vec::new();
    for title in alt_titles.iter().map(|title| title.trim()) {
        if title.is_empty() {
            continue;
        }
        let escaped = escape_markdown(title);
        if !titles.contains(&escaped) {
            titles.push(escaped);
        }
    }
    if !titles.is_empty() {
        let list = titles
            .iter()
            .map(|title| format!("- {title}"))
            .collect::<Vec<_>>()
            .join("\n");
        sections.push(format!("**Alternative Names:**\n{list}"));
    }
    (!sections.is_empty()).then(|| sections.join("\n\n"))
}

fn parse_status(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => 1,
        Some("completed") => 2,
        Some("dropped") => 7,
        _ => 0,
    }
}

fn parse_chapter_elements(
    elements: &[ElementRef<'_>],
    base: &Url,
    hide_locked: bool,
) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters = Vec::new();
    for element in elements {
        let locked = element.attr("data-reason").is_some();
        if locked && hide_locked {
            continue;
        }
        let link = if locked {
            abs_url(base, *element, "data-permalink")
        } else {
            abs_url(base, *element, "href")
        };
        let name = direct_child_spans(*element)
            .next()
            .and_then(|span| direct_child_spans(span).next())
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
        let date_text = direct_child_spans(*element)
            .next()
            .and_then(|span| direct_child_spans(span).nth(1))
            .map(jsoup_text);
        let date = date_text
            .as_deref()
            .map(|text| text.split(" · ").next().unwrap_or(text))
            .map_or(0, parse_date);
        chapters.push(SChapter {
            url: strip_domain(&link),
            name: if locked {
                format!("{LOCK_PREFIX}{name}")
            } else {
                name
            },
            content_access: if locked {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            chapter_number: -1.0,
            scanlator: None,
            date_upload: date,
            memo: serde_json::Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn parse_date(text: &str) -> i64 {
    let Ok(date) = chrono::NaiveDate::parse_from_str(text, "%b %d, %Y") else {
        return 0;
    };
    let Some(offset) = chrono::FixedOffset::east_opt(ZONE_OFFSET_SECONDS) else {
        return 0;
    };
    let Some(start) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    start
        .and_local_timezone(offset)
        .single()
        .map_or(0, |local| local.timestamp_millis())
}

fn encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let character = char::from(byte);
        if character.is_ascii_alphanumeric() || matches!(character, '-' | '.' | '_' | '~') {
            out.push(character);
        } else {
            out.push('%');
            let _formatted = write!(out, "{byte:02X}");
        }
    }
    out
}

fn base_host() -> Option<String> {
    Url::parse(BASE_URL)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
}

#[async_trait]
impl Source for Rinkocomics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(Self::build_filters(Some(&genres)));
        }
        let _preload = self.load_genres().await;
        Ok(Self::build_filters(None))
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(flag) = value
            && let Ok(mut guard) = self.hide_locked.lock()
        {
            *guard = flag;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, "views").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, "updated").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = crate::html::http_url(query) {
            return Ok(MangasPage {
                mangas: self.get_manga_by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        let genres = self.cached_genres();
        let url = Self::build_search_url(page, query.trim(), filters, genres.as_deref());
        let (doc, base) = self.get_doc(&url).await?;
        Self::parse_comics_page(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_manga_update(manga, chapters, fetch_chapters)
            .await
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
        let (doc, _base) = self.get_doc(&Self::chapter_url(chapter)).await?;
        let payload_selector = parse_selector("script#cwPages")?;
        let Some(payload) = doc.select(&payload_selector).next() else {
            return Ok(Vec::new());
        };
        let data: String = payload.text().collect();
        Ok(decode_pages(data.trim())?
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image),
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_follow_the_recorded_shape() {
        assert_eq!(Rinkocomics::comics_url(1), "https://rinkocomics.com/comic/");
        assert_eq!(
            Rinkocomics::comics_url(2),
            "https://rinkocomics.com/comic/page/2/"
        );
        let url = Rinkocomics::build_search_url(2, "love", &[], None);
        assert_eq!(
            url,
            "https://rinkocomics.com/comic/page/2/?q=love&sort=views"
        );
        let changes = [
            FilterChange {
                position: 0,
                select_state: Some(2),
                ..FilterChange::default()
            },
            FilterChange {
                position: 1,
                select_state: Some(3),
                ..FilterChange::default()
            },
        ];
        let url = Rinkocomics::build_search_url(1, "", &changes, None);
        assert_eq!(
            url,
            "https://rinkocomics.com/comic/?sort=new&status=season_end"
        );
    }

    #[test]
    fn statuses_map_to_smanga_codes() {
        assert_eq!(parse_status(Some("Ongoing")), 1);
        assert_eq!(parse_status(Some("Completed")), 2);
        assert_eq!(parse_status(Some("Dropped")), 7);
        assert_eq!(parse_status(Some("Whatever")), 0);
        assert_eq!(parse_status(None), 0);
    }

    #[test]
    fn dates_use_the_site_timezone() {
        assert_eq!(parse_date("Nov 30, 2026"), 1_795_971_600_000);
        assert_eq!(parse_date("not a date"), 0);
    }

    #[test]
    fn nonces_are_read_from_the_ajax_script() {
        let data = r#"var comicworld_ajax = {"ajax_url":"https://rinkocomics.com/wp-admin/admin-ajax.php","nonce":"f709a6756b"};"#;
        assert_eq!(nonce_of(data).as_deref(), Some("f709a6756b"));
        assert_eq!(nonce_of("nothing"), None);
    }
}
