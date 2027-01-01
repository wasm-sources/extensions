mod date;
mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::parse_relative_date;
use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://web1.mgkomik.cc";
const SOURCE_ID: i64 = 385_263_422_541_320_229;
const MANGA_CARD: &str = ".manga-card";
const TYPES: &[(&str, &str)] = &[
    ("Manga", "manga"),
    ("Manhua", "manhua"),
    ("Manhwa", "manhwa"),
];

const SORTS: &[(&str, &str)] = &[
    ("Relevance", "relevance"),
    ("Latest", "latest"),
    ("A-Z", "alphabet"),
    ("Most Views", "views"),
    ("New", "new"),
];

const STATUSES: &[(&str, &str)] = &[
    ("Semua", ""),
    ("Ongoing", "on-going"),
    ("Completed", "end"),
    ("Hiatus", "on-hold"),
];

const OPERATORS: &[(&str, &str)] = &[("Match ANY", ""), ("Match ALL", "1")];

const GENRES: &[(&str, &str)] = &[
    ("Action", "action"),
    ("Adaptation", "adaptation"),
    ("Adult", "adult"),
    ("Adventure", "adventure"),
    ("Animals", "animals"),
    ("Apocalypse", "apocalypse"),
    ("Childhood Friends", "childhood-friends"),
    ("Comedy", "comedy"),
    ("Cooking", "cooking"),
    ("Crime", "crime"),
    ("Demon", "demon"),
    ("Demons", "demons"),
    ("Drama", "drama"),
    ("Dungeons", "dungeons"),
    ("Ecchi", "ecchi"),
    ("Fantasy", "fantasy"),
    ("Fight", "fight"),
    ("Fighting", "fighting"),
    ("Full Color", "full-color"),
    ("Game", "game"),
    ("Gender Bender", "gender-bender"),
    ("Gore", "gore"),
    ("Harem", "harem"),
    ("Historical", "historical"),
    ("Horror", "horror"),
    ("Isekai", "isekai"),
    ("Josei", "josei"),
    ("Josei(W)", "joseiw"),
    ("Kids", "kids"),
    ("Magic", "magic"),
    ("Manga", "manga"),
    ("Mangatoon", "mangatoon"),
    ("Manhua", "manhua"),
    ("Manhwa", "manhwa"),
    ("Martial Arts", "martial-arts"),
    ("Mature", "mature"),
    ("Mecha", "mecha"),
    ("Medical", "medical"),
    ("Military", "military"),
    ("Modern", "modern"),
    ("Monsters", "monsters"),
    ("Murim", "murim"),
    ("Music", "music"),
    ("Mystery", "mystery"),
    ("Office Workers", "office-workers"),
    ("One-Shot", "one-shot"),
    ("Overpowered", "overpowered"),
    ("Police", "police"),
    ("Psychological", "psychological"),
    ("Regression", "regression"),
    ("Reincarnation", "reincarnation"),
    ("Revenge", "revenge"),
    ("Reverse Harem", "reverse-harem"),
    ("Rofan", "rofan"),
    ("Romance", "romance"),
    ("Royal family", "royal-family"),
    ("School", "school"),
    ("School Life", "school-life"),
    ("Sci-fi", "sci-fi"),
    ("Seinen", "seinen"),
    ("Shoujo", "shoujo"),
    ("Shoujo AI", "shouai"),
    ("Shoujo(G)", "shoujog"),
    ("Shounen", "shounen"),
    ("Slice of Life", "slice-of-life"),
    ("Smut", "smut"),
    ("Sports", "sports"),
    ("Super Power", "super-power"),
    ("Superhero", "superhero"),
    ("Supernatural", "supernatural"),
    ("Survival", "survival"),
    ("System", "system"),
    ("Thriller", "thriller"),
    ("Time Travel", "time-travel"),
    ("Tragedy", "tragedy"),
    ("Transmigration", "transmigration"),
    ("Vampire", "vampire"),
    ("Villainess", "villainess"),
    ("Violence", "violence"),
    ("War", "war"),
    ("Webtoon", "webtoon"),
    ("Webtoons", "webtoons"),
    ("Wuxia", "wuxia"),
    ("Yuri", "yuri"),
];

pub struct MGKomik {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl MGKomik {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MG Komik".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MG Komik ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    fn manga_url(path: &str) -> String {
        format!("{BASE_URL}/{}", path.trim_start_matches('/'))
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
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
}

fn encode(part: &str) -> String {
    use std::fmt::Write as _;

    let mut out = String::new();
    for byte in part.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn listing_url(order: &str, page: i32) -> String {
    format!("{BASE_URL}/komik/?filter=&order_by={order}&page={page}")
}

fn select_value<'a>(
    changes: &[FilterChange],
    position: i32,
    options: &'a [(&str, &str)],
) -> &'a str {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|state| options.get(state))
        .map_or("", |(_, value)| *value)
}

fn checked_values<'a>(
    changes: &'a [FilterChange],
    position: i32,
    options: &[(&str, &'a str)],
) -> Vec<&'a str> {
    let mut checked = Vec::new();
    for change in changes.iter().filter(|change| change.position == position) {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        if inner.check_box_state != Some(true) {
            continue;
        }
        if let Ok(index) = usize::try_from(inner.position)
            && let Some((_, value)) = options.get(index)
        {
            checked.push(*value);
        }
    }
    checked
}

fn search_url(query: &str, changes: &[FilterChange], page: i32) -> String {
    let mut pairs: Vec<(&str, String)> = Vec::new();
    if !query.trim().is_empty() {
        pairs.push(("q", query.to_owned()));
    }
    let order_by = select_value(changes, 0, SORTS);
    if !order_by.is_empty() && order_by != "relevance" {
        pairs.push(("order_by", order_by.to_owned()));
    }
    let status = select_value(changes, 1, STATUSES);
    if !status.is_empty() {
        pairs.push(("status", status.to_owned()));
    }
    for value in checked_values(changes, 2, TYPES) {
        pairs.push(("types[]", value.to_owned()));
    }
    let operator = select_value(changes, 3, OPERATORS);
    if !operator.is_empty() {
        pairs.push(("op", operator.to_owned()));
    }
    for value in checked_values(changes, 4, GENRES) {
        pairs.push(("genres[]", value.to_owned()));
    }
    pairs.push(("page", page.to_string()));
    let query: Vec<String> = pairs
        .iter()
        .map(|(name, value)| format!("{}={}", encode(name), encode(value)))
        .collect();
    format!("{BASE_URL}/search/?{}", query.join("&"))
}

fn path_of(href: &str) -> String {
    if href.starts_with("http") {
        Url::parse(href).map_or_else(|_| href.to_owned(), |url| url.path().to_owned())
    } else {
        href.to_owned()
    }
}

fn parse_listing(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_sel = parse_selector(MANGA_CARD)?;
    let link_sel = parse_selector("a[href]")?;
    let cover_sel = parse_selector("img.manga-cover")?;
    let title_sel = parse_selector(".manga-title")?;
    let mut mangas: Vec<SManga> = Vec::new();
    for card in doc.select(&card_sel) {
        let link = card.select(&link_sel).next().or_else(|| {
            (card.value().name() == "a" && card.attr("href").is_some()).then_some(card)
        });
        let Some(link) = link else {
            continue;
        };
        let href = link.attr("href").unwrap_or("").trim();
        if href.is_empty() {
            continue;
        }
        let url = path_of(href);
        if mangas.iter().any(|manga| manga.url == url) {
            continue;
        }
        let cover = card.select(&cover_sel).next();
        let title = match cover.map(|el| el.attr("alt").unwrap_or("").to_owned()) {
            Some(alt) => alt,
            None => card
                .select(&title_sel)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?,
        };
        let thumbnail_url = cover.map(|el| abs_url(base, el, "src"));
        mangas.push(SManga {
            url,
            title: Some(title),
            thumbnail_url,
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        });
    }
    let pagination_sel = parse_selector(".pagination a.page-link")?;
    let has_next_page = doc
        .select(&pagination_sel)
        .any(|el| jsoup_text(el).to_lowercase().contains("next"));
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn parse_manga_details(doc: &Html, base: &Url, manga: &SManga) -> Result<SManga, SourceError> {
    let title_sel = parse_selector(".manga-title")?;
    let cover_sel = parse_selector("img.manga-cover-large")?;
    let description_sel =
        parse_selector("#sinopsisContainer p, .manga-description .sinopsis-wrapper p")?;
    let genre_sel = parse_selector(".genre-tag")?;
    let ongoing_sel = parse_selector(".status-Ongoing, .status-ongoing")?;
    let completed_sel = parse_selector(".status-Completed, .status-completed")?;
    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .or_else(|| manga.title.clone());
    let thumbnail_url = doc
        .select(&cover_sel)
        .next()
        .map(|el| abs_url(base, el, "src"))
        .or_else(|| manga.thumbnail_url.clone());
    let description = doc.select(&description_sel).next().map(jsoup_text);
    let genre = doc
        .select(&genre_sel)
        .map(|el| jsoup_text(el).trim().to_owned())
        .collect::<Vec<_>>()
        .join(", ");
    let status = if doc.select(&ongoing_sel).next().is_some() {
        1
    } else if doc.select(&completed_sel).next().is_some() {
        2
    } else {
        0
    };
    Ok(SManga {
        url: manga.url.clone(),
        title,
        thumbnail_url,
        artist: None,
        author: None,
        description,
        genre: Some(genre),
        status,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn parse_chapters(doc: &Html, now_ms: i64) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = parse_selector("#chapterList .chapter-list-item")?;
    let link_sel = parse_selector("a.chapter-link")?;
    let number_sel = parse_selector(".chapter-number")?;
    let date_sel = parse_selector(".chapter-date")?;
    let mut chapters = Vec::new();
    for item in doc.select(&item_sel) {
        let Some(link) = item.select(&link_sel).next() else {
            continue;
        };
        let href = link.attr("href").unwrap_or("").trim();
        if href.is_empty() {
            continue;
        }
        let name = link
            .select(&number_sel)
            .next()
            .map_or_else(|| jsoup_text(link), jsoup_text);
        let date = link.select(&date_sel).next().map_or_default(jsoup_text);
        chapters.push(SChapter {
            url: path_of(href),
            name,
            chapter_number: -1.0,
            scanlator: None,
            date_upload: parse_relative_date(&date, now_ms),
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn build_filters() -> Vec<Filter> {
    let checkboxes = |options: &[(&str, &str)]| -> Vec<Filter> {
        options
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect()
    };
    vec![
        Filter::Select {
            name: "Urutkan".to_owned(),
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
        Filter::Group {
            name: "Tipe".to_owned(),
            filters: checkboxes(TYPES),
        },
        Filter::Select {
            name: "Cocokan Genre".to_owned(),
            values: OPERATORS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Group {
            name: "Genre".to_owned(),
            filters: checkboxes(GENRES),
        },
    ]
}

#[async_trait]
impl Source for MGKomik {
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
        let (doc, base) = self.get_doc(listing_url("trending", page)).await?;
        parse_listing(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(listing_url("latest", page)).await?;
        parse_listing(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = search_url(query, filters, page);
        let (doc, base) = self.get_doc(url).await?;
        parse_listing(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(Self::manga_url(&manga.url)).await?;
        let details = parse_manga_details(&doc, &base, &manga)?;
        let chapters = parse_chapters(&doc, (self.now)())?;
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
        let manga_url = manga.map(|manga| Self::manga_url(&manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::manga_url(&chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(Self::manga_url(&chapter.url)).await?;
        let image_sel = parse_selector(".reading-content img[src]")?;
        Ok(doc
            .select(&image_sel)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, img, "src")),
                music_key: None,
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
    fn info_matches_the_extension() {
        let source = MGKomik::new("id", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.info().id, SOURCE_ID);
        assert_eq!(source.info().display_name, "MG Komik (ID)");
        assert!(source.info().supports_latest);
    }

    #[test]
    fn listing_urls_follow_the_original() {
        assert_eq!(
            listing_url("trending", 1),
            "https://web1.mgkomik.cc/komik/?filter=&order_by=trending&page=1"
        );
        assert_eq!(
            listing_url("latest", 2),
            "https://web1.mgkomik.cc/komik/?filter=&order_by=latest&page=2"
        );
    }

    #[test]
    fn search_urls_skip_default_filters() {
        assert_eq!(
            search_url("love", &[], 1),
            "https://web1.mgkomik.cc/search/?q=love&page=1"
        );
        let sort = [FilterChange {
            position: 0,
            select_state: Some(2),
            ..FilterChange::default()
        }];
        assert_eq!(
            search_url("", &sort, 1),
            "https://web1.mgkomik.cc/search/?order_by=alphabet&page=1"
        );
    }

    #[test]
    fn relative_paths_keep_the_query_of_absolute_hrefs() {
        assert_eq!(path_of("/komik/test/"), "/komik/test/");
        assert_eq!(
            path_of("https://web1.mgkomik.cc/komik/test/?x=1"),
            "/komik/test/"
        );
    }
}
