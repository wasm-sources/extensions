#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{BloggerDto, BloggerFeedEntryDto};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://idol.gravureprincess.date";
const SOURCE_ID: i64 = 5_414_342_435_310_010_512;
const MAX_RESULTS: usize = 25;
const FILTER_HINT: &str = "「リセット」をタップしてフィルターを読み込む";

const IDOLS: &[&str] = &[
    "Nogizaka46",
    "AKB48",
    "NMB48",
    "Keyakizaka46",
    "HKT48",
    "SKE48",
    "NGT48",
    "SUPER☆GiRLS",
    "Morning Musume",
    "Dempagumi.inc",
    "Angerme",
    "Juice=Juice",
    "NijiCon-虹コン",
    "Houkago Princess",
    "Magical Punchline",
    "Idoling!!!",
    "Rev. from DVL",
    "Link STAR`s",
    "LADYBABY",
    "℃-ute",
    "Country Girls",
    "Up Up Girls (Kakko Kari)",
    "Yumemiru Adolescence",
    "Shiritsu Ebisu Chugaku",
    "Tenkoushoujo Kagekidan",
    "Drop",
    "Steam Girls",
    "Kamen Joshi's",
    "LinQ",
    "Doll☆Element",
    "TrySail",
    "Akihabara Backstage Pass",
    "Palet",
    "Passport☆",
    "Ange☆Reve",
    "BiSH",
    "Ciao Bella Cinquetti",
    "Gekidanherbest",
    "Haraeki Stage Ace",
    "Ru:Run",
    "SDN48",
];

const MAGAZINES: &[&str] = &[
    "FLASH",
    "Weekly Playboy",
    "FRIDAY Magazine",
    "Young Jump",
    "Young Magazine",
    "BLT",
    "ENTAME",
    "EX-Taishu",
    "SPA! Magazine",
    "Young Gangan",
    "UTB",
    "Young Animal",
    "Young Champion",
    "Big Comic Spirtis",
    "Shonen Magazine",
    "BUBKA",
    "BOMB",
    "Shonen Champion",
    "Manga Action",
    "Weekly Shonen Sunday",
    "Photobooks",
    "BRODY",
    "Hustle Press",
    "ANAN Magazine",
    "SMART Magazine",
    "Young Sunday",
    "Gravure The Television",
    "CD&DL My Girl",
    "Daily LoGiRL",
    "Shukan Taishu",
    "Girls! Magazine",
    "Soccer Game King",
    "Weekly Georgia",
    "Sunday Magazine",
    "Mery Magazine",
];

pub struct IdolGravureprincessDate {
    info: SourceInfo,
    net: Net,
    categories: Mutex<Option<Vec<String>>>,
}

fn xhr(request: Request) -> Request {
    request.header("X-Requested-With", "XMLHttpRequest")
}

fn api_url(page: i32, query: Option<&str>) -> String {
    let start_index = i32::try_from(MAX_RESULTS).unwrap_or(i32::MAX) * (page - 1) + 1;
    let mut url = format!(
        "{BASE_URL}/feeds/posts/default?alt=json&max-results={MAX_RESULTS}&start-index={start_index}"
    );
    if let Some(query) = query {
        let encoded = url::form_urlencoded::byte_serialize(query.as_bytes()).collect::<String>();
        url.push_str("&q=");
        url.push_str(&encoded.replace('+', "%20"));
    }
    url
}

fn without_domain(raw: &str) -> String {
    let Ok(parsed) = Url::parse(raw) else {
        return raw.to_owned();
    };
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
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn attr_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => {
            base.join(value).map_or_else(|_| String::new(), Into::into)
        }
        _ => String::new(),
    }
}

fn label_group(name: &str, labels: &[&str]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: labels
            .iter()
            .map(|label| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    }
}

fn base_filters() -> Vec<Filter> {
    vec![
        label_group("Idol", IDOLS),
        label_group("Magazines", MAGAZINES),
    ]
}

fn others(categories: &[String]) -> Vec<&str> {
    let known: Vec<&str> = IDOLS.iter().chain(MAGAZINES).copied().collect();
    categories
        .iter()
        .map(String::as_str)
        .filter(|term| !known.contains(term))
        .collect()
}

fn build_filters(categories: &[String]) -> Vec<Filter> {
    let mut filters = base_filters();
    let extras = others(categories);
    if !extras.is_empty() {
        filters.push(label_group("Other", &extras));
    }
    filters
}

fn selected_labels(changes: &[FilterChange], groups: &[usize]) -> Vec<(usize, usize)> {
    let mut checked = Vec::new();
    for (group, size) in groups.iter().enumerate() {
        let Ok(position) = i32::try_from(group) else {
            continue;
        };
        for change in changes.iter().filter(|change| change.position == position) {
            let Some(child) = change.group_change.as_deref() else {
                continue;
            };
            if child.check_box_state != Some(true) {
                continue;
            }
            let Ok(item) = usize::try_from(child.position) else {
                continue;
            };
            if item < *size && !checked.contains(&(group, item)) {
                checked.push((group, item));
            }
        }
    }
    checked
}

fn search_query(query: &str, labels: &[(&str, Vec<&str>)], changes: &[FilterChange]) -> String {
    let sizes: Vec<usize> = labels.iter().map(|(_, items)| items.len()).collect();
    let checked = selected_labels(changes, &sizes);
    let mut out = String::new();
    for (group, (_, items)) in labels.iter().enumerate() {
        for (item, name) in items.iter().enumerate() {
            if checked.contains(&(group, item)) {
                out.push_str(" label:\"");
                out.push_str(name);
                out.push('"');
            }
        }
    }
    if !query.is_empty() {
        out.push(' ');
        out.push_str(query);
    }
    out.trim().to_owned()
}

impl IdolGravureprincessDate {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Idol. gravureprincess .date".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Idol. gravureprincess .date ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            categories: Mutex::new(None),
        }
    }

    fn cached_categories(&self) -> Option<Vec<String>> {
        self.categories.lock().ok().and_then(|guard| guard.clone())
    }

    fn store_categories(&self, categories: Vec<String>) {
        if let Ok(mut guard) = self.categories.lock() {
            *guard = Some(categories);
        }
    }

    fn to_manga(entry: &BloggerFeedEntryDto) -> Result<SManga, SourceError> {
        let href = entry
            .link
            .iter()
            .find(|link| link.rel == "alternate")
            .map(|link| link.href.clone())
            .ok_or_else(|| SourceError::Other("missing alternate link".to_owned()))?;
        let content = Html::parse_fragment(&entry.content.t);
        let img = selector("img")?;
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        let thumbnail = content
            .select(&img)
            .next()
            .map(|element| attr_url(&base, element, "src"));
        Ok(SManga {
            url: without_domain(&format!("{href}#{}", entry.published.t)),
            title: Some(entry.title.t.clone()),
            thumbnail_url: thumbnail,
            genre: Some(
                entry
                    .category
                    .iter()
                    .map(|category| category.term.clone())
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            status: 2,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            ..SManga::default()
        })
    }

    async fn manga_list(&self, page: i32, query: Option<&str>) -> Result<MangasPage, SourceError> {
        let response = self
            .net
            .send(xhr(Request::get(api_url(page, query))))
            .await?
            .success()?;
        let dto: BloggerDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid json response: {error}")))?;
        let mangas = dto
            .feed
            .entry
            .iter()
            .map(IdolGravureprincessDate::to_manga)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            has_next_page: dto.feed.entry.len() == MAX_RESULTS,
            mangas,
        })
    }

    async fn load_categories(&self) -> Result<Vec<String>, SourceError> {
        let response = self
            .net
            .send(xhr(Request::get(api_url(1, None))))
            .await?
            .success()?;
        let dto: BloggerDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid json response: {error}")))?;
        Ok(dto
            .feed
            .category
            .iter()
            .map(|category| category.term.clone())
            .collect())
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
impl Source for IdolGravureprincessDate {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(categories) = self.cached_categories() {
            return Ok(build_filters(&categories));
        }
        if let Ok(categories) = self.load_categories().await {
            self.store_categories(categories);
        }
        let mut filters = base_filters();
        if !filters.is_empty() {
            filters.push(Filter::Separator {
                name: String::new(),
            });
        }
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
        Ok(filters)
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(page, None).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let categories = self.cached_categories().unwrap_or_default();
        let extras = others(&categories);
        let labels = vec![
            ("Idol", IDOLS.to_vec()),
            ("Magazines", MAGAZINES.to_vec()),
            ("Other", extras),
        ];
        let search = search_query(query, &labels, changes);
        self.manga_list(page, Some(&search)).await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (url, date) = manga
            .url
            .split_once('#')
            .map_or((manga.url.clone(), manga.url.clone()), |(url, date)| {
                (url.to_owned(), date.to_owned())
            });
        let chapter = SChapter {
            url,
            name: "Gallery".to_owned(),
            date_upload: chrono::DateTime::parse_from_rfc3339(&date)
                .map_or(0, |dt| dt.timestamp_millis()),
            ..SChapter::default()
        };
        manga.initialized = true;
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
        Ok((
            manga.map(|manga| {
                let url = format!("{BASE_URL}{}", manga.url);
                url.split('#').next().unwrap_or(&url).to_owned()
            }),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(xhr(Request::get(format!("{BASE_URL}{}", chapter.url))))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let links = selector("div.post-body a")?;
        let pages = doc
            .select(&links)
            .filter(|link| {
                link.children()
                    .filter_map(ElementRef::wrap)
                    .any(|child| child.value().name() == "img")
            })
            .enumerate()
            .map(|(index, link)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(attr_url(&base, link, "href")),
                music_key: None,
            })
            .collect();
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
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
        if let Some(sender) = progress {
            let _ = sender.send(100).await;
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
    fn builds_the_feed_url_from_the_page() {
        assert_eq!(
            api_url(1, None),
            "https://idol.gravureprincess.date/feeds/posts/default?alt=json&max-results=25&start-index=1"
        );
        assert_eq!(
            api_url(2, None),
            "https://idol.gravureprincess.date/feeds/posts/default?alt=json&max-results=25&start-index=26"
        );
    }

    #[test]
    fn percent_encodes_the_search_query_like_okhttp() {
        assert_eq!(
            api_url(1, Some("label:\"AKB48\" love")),
            "https://idol.gravureprincess.date/feeds/posts/default?alt=json&max-results=25&start-index=1&q=label%3A%22AKB48%22%20love"
        );
    }

    #[test]
    fn strips_the_domain_but_keeps_the_fragment() {
        assert_eq!(
            without_domain(
                "http://idol.gravureprincess.date/2024/08/post.html#2024-08-07T16:00:00.013+07:00"
            ),
            "/2024/08/post.html#2024-08-07T16:00:00.013+07:00"
        );
        assert_eq!(
            without_domain("https://example.org/a/b?x=1#y"),
            "/a/b?x=1#y"
        );
    }

    #[test]
    fn lists_only_the_categories_outside_the_built_in_filters() {
        let categories = vec![
            "AKB48".to_owned(),
            "New Idol".to_owned(),
            "FLASH".to_owned(),
        ];
        assert_eq!(others(&categories), vec!["New Idol"]);
    }

    #[test]
    fn builds_label_groups_and_keeps_the_separator_out() {
        let filters = build_filters(&[]);
        assert_eq!(filters.len(), 2);
        let filters = build_filters(&["Extra".to_owned()]);
        assert_eq!(filters.len(), 3);
    }

    #[test]
    fn joins_the_selected_labels_with_the_query() {
        let labels = vec![
            ("Idol", vec!["AKB48", "NMB48"]),
            ("Magazines", vec!["FLASH"]),
        ];
        let changes = vec![
            FilterChange {
                position: 0,
                group_change: Some(Box::new(FilterChange {
                    position: 1,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
            FilterChange {
                position: 1,
                group_change: Some(Box::new(FilterChange {
                    position: 0,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
        ];
        assert_eq!(
            search_query("love", &labels, &changes),
            "label:\"NMB48\" label:\"FLASH\" love"
        );
    }

    #[test]
    fn ignores_unchecked_and_out_of_range_labels() {
        let labels = vec![("Idol", vec!["AKB48"])];
        let changes = vec![
            FilterChange {
                position: 0,
                group_change: Some(Box::new(FilterChange {
                    position: 0,
                    check_box_state: Some(false),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
            FilterChange {
                position: 0,
                group_change: Some(Box::new(FilterChange {
                    position: 9,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
        ];
        assert_eq!(search_query("", &labels, &changes), "");
    }
}
