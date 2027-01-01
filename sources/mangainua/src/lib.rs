#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{Datelike, TimeZone, Utc};
use ext_common::api::{
    Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter, SManga,
    Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use serde_json::{Map, Value};
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manga.in.ua";
const SEARCH_PATH: &str = "/engine/ajax/mgsearch.php";
const CHAPTERS_PATH: &str = "/engine/ajax/controller.php?mod=mgchapters";
const PAGINATION: i32 = 36;
const SITE_TAGS_PREF: &str = "site_hidden_tags";
const SITE_TAGS_PREF_TITLE: &str = "Приховані категорії";
const SITE_TAGS_PREF_SUM: &str = "\n\nⓘЦі категорії завжди будуть приховані в 'Популярне', 'Новинки' та 'Фільтр'.\n\nⓘЯкщо список категорій порожній, зайдіть 'Огляд' -> 'Джерела' -> Manga/in/UA -> 'Фільтр' та натисніть 'Скинути'";

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Популярні за місяць", "pop"),
    ("Популярні за тиждень", "week"),
    ("Нові на сайті", "new"),
    ("За оцінкою", "rate"),
    ("Найбільше коментарів", "comm"),
    ("Найбільше переглядів", "views"),
    ("Найбільше розділів", "ch"),
    ("За назвою (А–Я)", "name"),
    ("Рік: новіші", "year"),
    ("Рік: старіші", "old"),
];

const CATEGORY_OPTIONS: &[(&str, &str)] = &[
    ("Манґа", "manga"),
    ("Манхва", "manhwa"),
    ("Маньхва", "manhua"),
    ("Вебманхва", "web-manhwa"),
    ("Вебманьхва", "web-manhua"),
    ("Ваншот", "one-shot"),
    ("Доджінші", "dojinshi"),
    ("Мальопис", "malopys"),
];

const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Триває", "Триває"),
    ("Закінчено", "Закінчений"),
    ("Невідомо", "Невідомо"),
    ("Покинуто", "Покинуто"),
    ("Заморожено", "Заморожено"),
];

const AGE_OPTIONS: &[(&str, &str)] = &[
    ("Будь-який вік", "0"),
    ("Від 12 років", "12"),
    ("Від 16 років", "16"),
    ("Від 18 років", "18"),
];

pub struct Mangainua {
    info: SourceInfo,
    net: Net,
    now: Clock,
    prefs: Mutex<Prefs>,
}

#[derive(Default)]
struct Prefs {
    hidden_tags: Vec<String>,
}

impl Mangainua {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 7_444_761_572_611_117_628,
                name: "MANGA/in/UA".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("MANGA/in/UA ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            prefs: Mutex::new(Prefs::default()),
        }
    }

    fn hidden_tags(&self) -> Vec<String> {
        self.prefs
            .lock()
            .map_or_else(|_| Vec::new(), |prefs| prefs.hidden_tags.clone())
    }

    async fn fetch_to_file(&self, url: &str) -> Result<ext_common::api::Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn fetch_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn search_page(
        &self,
        sort_by: &str,
        page: i32,
        changes: &[FilterChange],
        query: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let hidden = self.hidden_tags();
        let url = build_search_url(sort_by, page, changes, query, &hidden, (self.now)())?;
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let data: SearchWrapper = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        let mangas = data
            .items
            .into_iter()
            .filter_map(|item| to_manga(item, &base))
            .collect();
        let pages = data.pages.unwrap_or(1);
        Ok(MangasPage {
            mangas,
            has_next_page: page < pages,
        })
    }

    async fn fetch_manga(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let (doc, base) = self
            .fetch_document(&format!("{BASE_URL}{}", manga.url))
            .await?;
        let title = select_first(&doc, ".mt-title").map_or_default(own_text);
        let rating = select_first(&doc, ".mgr-total .mgr-total__val")
            .map(text)
            .and_then(|value| value.parse::<f64>().ok());
        let votes = select_first(&doc, ".mgr-summary__meta span[data-votes]")
            .map(text)
            .and_then(|value| value.parse::<i64>().ok());
        let description = select_first(&doc, ".mt-desc").map(text);
        let thumbnail_url = select_first(&doc, ".mt-cover img").map(|img| img_attr(&base, img));
        let status = match select_first(&doc, ".mt-status a").map(text).as_deref() {
            Some("Триває") => 1,
            Some("Заморожено") => 6,
            Some("Покинуто") => 7,
            Some("Закінчений") => 2,
            _ => 0,
        };
        let status = if doc
            .select(&parse_selector(".mt-tags-row .mt-tag--warn")?)
            .any(|e| text(e).contains("Ліцензовано"))
        {
            3
        } else {
            status
        };
        let mut genres = Vec::new();
        if let Some(kind) = select_first(&doc, ".mt-tag--type").map(text) {
            genres.push(kind);
        }
        if let Ok(sel) = parse_selector(".mt-genres a") {
            genres.extend(doc.select(&sel).map(text));
        }
        let mut builder = MarkdownText::default();
        builder.rating(rating, votes);
        builder.description(description.as_deref());
        let id = manga
            .memo
            .get("id")
            .and_then(Value::as_str)
            .map_or_else(|| manga_id_from_url(&manga.url), str::to_owned);
        let mut memo = Map::new();
        memo.insert("id".to_owned(), Value::String(id));
        Ok(SManga {
            url: manga.url.clone(),
            title: Some(title),
            artist: None,
            author: None,
            rating: rating
                .filter(|s| *s > 0.0 && votes != Some(0))
                .and_then(|score| {
                    ext_common::metadata::rating_from_scale(
                        score,
                        10.0,
                        votes.and_then(|v| i32::try_from(v).ok()),
                    )
                }),
            original_language: match select_first(&doc, ".mt-tag--type").map(text).as_deref() {
                Some("Манґа" | "Доджінші") => Some("ja"),
                Some("Манхва" | "Вебманхва") => Some("ko"),
                Some("Маньхва" | "Вебманьхва") => Some("zh"),
                Some("Мальопис") => Some("uk"),
                _ => None,
            }
            .map(str::to_owned),
            stats: ext_common::api::MangaStats {
                followers: Some(
                    doc.select(&parse_selector(".mt-userlists .value")?)
                        .filter_map(|e| text(e).parse::<i64>().ok())
                        .sum(),
                )
                .filter(|v| *v > 0),
                ..Default::default()
            },
            description: builder.build(),
            genre: Some(genres.join(", ")),
            genres,
            status,
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo,
            ..Default::default()
        })
    }

    async fn fetch_chapters(&self, manga_id: &str) -> Result<Vec<SChapter>, SourceError> {
        let body = format!("news_id={manga_id}");
        let request = Request::post(format!("{BASE_URL}{CHAPTERS_PATH}"), body.into_bytes())
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(request).await?.success()?;
        let data: ChaptersWrapper = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        let mut chapters: Vec<SChapter> = data
            .chapters
            .into_iter()
            .map(Chapter::into_schapter)
            .collect();
        chapters.reverse();
        Ok(chapters)
    }
}

#[async_trait]
impl Source for Mangainua {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let selected = self.hidden_tags();
        Ok(vec![Preference::MultiSelectListPreference {
            key: Some(SITE_TAGS_PREF.to_owned()),
            title: Some(SITE_TAGS_PREF_TITLE.to_owned()),
            summary: Some(format!("Не вибрано{SITE_TAGS_PREF_SUM}")),
            visible: true,
            enabled: true,
            current_value: Some(selected),
            default: Some(Vec::new()),
            dialog_title: Some("Виберіть категорії які потрібно сховати".to_owned()),
            dialog_message: None,
            entries: Vec::new(),
            entry_values: Vec::new(),
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Multi(values) = value
            && let Ok(mut prefs) = self.prefs.lock()
        {
            prefs.hidden_tags = values;
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_page("pop", page, &[], None).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_page("new", page, &[], None).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = sort_value(filters);
        self.search_page(&sort, page, filters, Some(query)).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_id = manga
            .memo
            .get("id")
            .and_then(Value::as_str)
            .map_or_else(|| manga_id_from_url(&manga.url), str::to_owned);
        let details = if fetch_details || manga.memo.get("id").and_then(Value::as_str).is_none() {
            Some(self.fetch_manga(&manga).await?)
        } else {
            None
        };
        let chapters = if fetch_chapters {
            self.fetch_chapters(&manga_id).await?
        } else {
            chapters
        };
        let mut manga = details.unwrap_or(manga);
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        match &page.image_url {
            Some(url) if !url.is_empty() => Ok(url.clone()),
            _ => Err(SourceError::Other("missing image url".to_owned())),
        }
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<tokio::sync::mpsc::Sender<i32>>,
    ) -> Result<ext_common::api::Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<ext_common::api::Fetched, SourceError> {
        self.fetch_to_file(url).await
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
        let (doc, base) = self
            .fetch_document(&format!("{BASE_URL}{}", chapter.url))
            .await?;
        let sel = parse_selector(".rd-pages img")?;
        Ok(doc
            .select(&sel)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(img_attr(&base, img)),
                music_key: None,
            })
            .collect())
    }
}

#[derive(Deserialize)]
struct SearchWrapper {
    pages: Option<i32>,
    items: Vec<SearchManga>,
}

#[derive(Deserialize)]
struct SearchManga {
    id: i64,
    name: String,
    img: String,
    url: String,
}

#[derive(Deserialize)]
struct ChaptersWrapper {
    chapters: Vec<Chapter>,
}

#[derive(Deserialize)]
struct Chapter {
    tom: String,
    num: String,
    name: String,
    link: String,
    date: i64,
    team: String,
}

impl Chapter {
    fn into_schapter(self) -> SChapter {
        let url = Url::parse(BASE_URL)
            .and_then(|base| base.join(&self.link))
            .map_or_else(|_| self.link.clone(), |parsed| parsed.path().to_owned());
        let scanlator = (!self.team.is_empty()).then_some(self.team.clone());
        let mut name = format!("Том {} Розділ {}", self.tom, self.num);
        if !self.name.is_empty() {
            name.push(' ');
            name.push_str(&self.name);
        }
        SChapter {
            url,
            name,
            number: self
                .num
                .parse()
                .ok()
                .map(ext_common::metadata::chapter_number_string),
            volume: self.tom.parse::<i32>().ok().map(|n| n.to_string()),
            scanlators: scanlator.iter().cloned().collect(),
            chapter_number: self.num.parse::<f32>().unwrap_or(-1.0),
            scanlator,
            date_upload: self.date.saturating_mul(1000),
            memo: Map::new(),
            ..Default::default()
        }
    }
}

fn to_manga(item: SearchManga, base: &Url) -> Option<SManga> {
    if item.img.is_empty() {
        return None;
    }
    let thumbnail_url = base.join(&item.img).ok().map(|url| url.to_string());
    let url = base.join(&item.url).ok()?.path().to_owned();
    let mut memo = Map::new();
    memo.insert("id".to_owned(), Value::String(item.id.to_string()));
    Some(SManga {
        url,
        title: Some(item.name),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo,
        ..Default::default()
    })
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn select_first<'a>(doc: &'a Html, css: &str) -> Option<ElementRef<'a>> {
    let sel = Selector::parse(css).ok()?;
    doc.select(&sel).next()
}

fn text(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(node) => Some(node.text.as_ref()),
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

fn img_attr(base: &Url, el: ElementRef<'_>) -> String {
    let attr = if el.attr("data-src").is_some() {
        "data-src"
    } else {
        "src"
    };
    el.attr(attr)
        .and_then(|value| base.join(value.trim()).ok())
        .map_or_else(String::new, |url| url.to_string())
}

fn manga_id_from_url(url: &str) -> String {
    let file = url.rsplit('/').next().unwrap_or("");
    file.chars().take_while(char::is_ascii_digit).collect()
}

fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Сортувати".to_owned(),
            values: SORT_OPTIONS
                .iter()
                .map(|(name, _)| (*name).to_owned())
                .collect(),
            default: 0,
        },
        check_group("Тип", CATEGORY_OPTIONS),
        check_group("Статус перекладу", STATUS_OPTIONS),
        check_group("Вік", AGE_OPTIONS),
        range_group("Розділів"),
        range_group("Рік"),
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Натисніть «Скинути», щоб завантажити фільтри".to_owned(),
        },
    ]
}

fn check_group(name: &str, options: &[(&str, &str)]) -> Filter {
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

fn range_group(name: &str) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: vec![
            Filter::Text {
                name: "Від".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "До".to_owned(),
                default: String::new(),
            },
        ],
    }
}

#[derive(Default)]
struct SearchState {
    sort: String,
    categories: Vec<bool>,
    statuses: Vec<bool>,
    ages: Vec<bool>,
    size: [String; 2],
    years: [String; 2],
}

impl SearchState {
    fn new() -> Self {
        Self {
            sort: "pop".to_owned(),
            categories: vec![false; CATEGORY_OPTIONS.len()],
            statuses: vec![false; STATUS_OPTIONS.len()],
            ages: vec![false; AGE_OPTIONS.len()],
            size: std::array::from_fn(|_| String::new()),
            years: std::array::from_fn(|_| String::new()),
        }
    }

    fn apply(&mut self, change: &FilterChange) {
        match change.position {
            0 => {
                if let Some(index) = change
                    .select_state
                    .and_then(|state| usize::try_from(state).ok())
                    && let Some((_, value)) = SORT_OPTIONS.get(index)
                {
                    (*value).clone_into(&mut self.sort);
                }
            }
            1 => apply_checkbox(&mut self.categories, change),
            2 => apply_checkbox(&mut self.statuses, change),
            3 => apply_checkbox(&mut self.ages, change),
            4 => apply_text(&mut self.size, change),
            5 => apply_text(&mut self.years, change),
            _ => {}
        }
    }

    fn selected(options: &[(&str, &str)], states: &[bool]) -> Option<String> {
        let values: Vec<&str> = options
            .iter()
            .zip(states)
            .filter(|(_, selected)| **selected)
            .map(|((_, value), _)| *value)
            .collect();
        (!values.is_empty()).then(|| values.join(","))
    }
}

fn apply_checkbox(target: &mut [bool], change: &FilterChange) {
    let Some(inner) = change.group_change.as_deref() else {
        return;
    };
    if let Some(checked) = inner.check_box_state
        && let Ok(position) = usize::try_from(inner.position)
        && let Some(slot) = target.get_mut(position)
    {
        *slot = checked;
    }
}

fn apply_text(target: &mut [String; 2], change: &FilterChange) {
    let Some(inner) = change.group_change.as_deref() else {
        return;
    };
    if let Some(value) = &inner.text_state
        && let Ok(position) = usize::try_from(inner.position)
        && let Some(slot) = target.get_mut(position)
    {
        slot.clone_from(value);
    }
}

fn sort_value(changes: &[FilterChange]) -> String {
    let mut state = SearchState::new();
    for change in changes {
        state.apply(change);
    }
    state.sort
}

fn build_search_url(
    sort_by: &str,
    page: i32,
    changes: &[FilterChange],
    query: Option<&str>,
    hidden_tags: &[String],
    now_ms: i64,
) -> Result<Url, SourceError> {
    let mut state = SearchState::new();
    sort_by.clone_into(&mut state.sort);
    for change in changes {
        state.apply(change);
    }
    let current_year = Utc
        .timestamp_millis_opt(now_ms)
        .single()
        .map_or(2026, |date| date.year());
    let mut params: Vec<(&str, String)> = Vec::new();
    if let Some(value) = SearchState::selected(CATEGORY_OPTIONS, &state.categories) {
        params.push(("type", value));
    }
    if let Some(value) = SearchState::selected(STATUS_OPTIONS, &state.statuses) {
        params.push(("st", value));
    }
    if let Some(value) = SearchState::selected(AGE_OPTIONS, &state.ages) {
        params.push(("age", value));
    }
    if let Some(min) = positive(&state.size[0]) {
        params.push(("c1", format!("{min}.1")));
    }
    if let Some(max) = positive(&state.size[1]) {
        params.push(("c2", max.to_string()));
    }
    if let Some(min) = positive(&state.years[0]) {
        params.push(("y1", min.clamp(1961, current_year).to_string()));
    }
    if let Some(max) = positive(&state.years[1]) {
        params.push(("y2", max.clamp(1961, current_year).to_string()));
    }
    if changes.is_empty() && !hidden_tags.is_empty() {
        params.push(("xg", hidden_tags.join(",")));
    }
    let mut url = Url::parse(&format!("{BASE_URL}{SEARCH_PATH}"))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("mode", "catalog");
        for (key, value) in params {
            pairs.append_pair(key, &value);
        }
        pairs.append_pair("sort", sort_by);
        pairs.append_pair("page", &page.to_string());
        pairs.append_pair("per", &PAGINATION.to_string());
        if let Some(query) = query.filter(|query| !query.is_empty()) {
            pairs.append_pair("q", query);
        }
    }
    Ok(url)
}

fn positive(raw: &str) -> Option<i32> {
    raw.trim().parse::<i32>().ok().filter(|value| *value > 0)
}

#[derive(Default)]
struct MarkdownText {
    sections: Vec<String>,
}

impl MarkdownText {
    fn add(&mut self, section: Option<String>) {
        if let Some(section) = section
            && !section.trim().is_empty()
        {
            self.sections.push(section);
        }
    }

    fn rating(&mut self, value: Option<f64>, votes: Option<i64>) {
        let Some(value) = value.filter(|value| value.is_finite()) else {
            return;
        };
        let votes = votes.map_or_else(String::new, |votes| format!(" ({votes})"));
        self.add(Some(format!(
            "{} {}{votes}",
            rating_stars(value),
            format_rating(value)
        )));
    }

    fn description(&mut self, value: Option<&str>) {
        self.add(value.map(|text| escape_markdown(text.trim())));
    }

    fn build(self) -> Option<String> {
        let joined = self.sections.join("\n\n");
        (!joined.is_empty()).then_some(joined)
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to 0..=10 before cast"
)]
fn rating_stars(rating: f64) -> String {
    let halves = (rating - 0.5).ceil().clamp(0.0, 10.0) as usize;
    format!(
        "{}{}{}",
        "★".repeat(halves / 2),
        "✬".repeat(halves % 2),
        "☆".repeat(5usize.saturating_sub(halves.div_ceil(2)))
    )
}

fn format_rating(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    let formatted = format!("{rounded:.2}");
    formatted
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

fn escape_markdown(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn select_change(index: i32) -> FilterChange {
        FilterChange {
            position: 0,
            select_state: Some(index),
            ..FilterChange::default()
        }
    }

    #[test]
    fn search_url_keeps_the_original_parameter_order() {
        let url = build_search_url("pop", 1, &[], None, &[], 0).unwrap();
        assert_eq!(
            url.as_str(),
            "https://manga.in.ua/engine/ajax/mgsearch.php?mode=catalog&sort=pop&page=1&per=36"
        );
        let url = build_search_url("pop", 2, &[], Some("love"), &[], 0).unwrap();
        assert_eq!(
            url.as_str(),
            "https://manga.in.ua/engine/ajax/mgsearch.php?mode=catalog&sort=pop&page=2&per=36&q=love"
        );
    }

    #[test]
    fn sort_change_picks_the_option_value() {
        assert_eq!(sort_value(&[select_change(1)]), "week");
        assert_eq!(sort_value(&[select_change(9)]), "old");
        assert_eq!(sort_value(&[]), "pop");
    }

    #[test]
    fn manga_id_is_the_leading_number_of_the_file_name() {
        assert_eq!(
            manga_id_from_url("/mangas/isekai/7926-cogo-razu.html"),
            "7926"
        );
        assert_eq!(manga_id_from_url("/mangas/x/zzz.html"), "");
    }
}
