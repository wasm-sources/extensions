#[cfg(target_arch = "wasm32")]
mod wasm;

mod api;
mod descramble;
mod dto;
mod markdown;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, RateLimit, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::api::{Query, site_path};
use crate::dto::SessionDto;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://comico.moe";
const SOURCE_IDS: &[(&str, i64)] = &[
    ("ar", 5_086_884_720_719_915_296),
    ("bg", 4_867_333_330_493_886_170),
    ("bn", 5_771_818_070_748_986_010),
    ("ca", 3_095_020_905_698_703_818),
    ("cs", 1_171_010_610_016_753_962),
    ("da", 2_369_664_645_191_754_649),
    ("de", 3_396_241_375_451_841_274),
    ("el", 5_511_065_944_956_127_583),
    ("en", 3_559_700_891_137_241_617),
    ("es", 421_001_713_198_839_926),
    ("es-419", 5_793_495_785_431_743_938),
    ("fa", 8_197_032_226_162_363_938),
    ("fi", 6_822_549_393_919_955_296),
    ("fil", 107_972_799_376_904_944),
    ("fr", 2_624_924_122_741_823_168),
    ("he", 1_874_051_649_296_932_808),
    ("hi", 3_888_160_485_731_979_410),
    ("hu", 1_386_468_833_470_974_396),
    ("id", 5_891_861_694_225_720_576),
    ("it", 2_053_987_919_540_385_824),
    ("ja", 1_749_672_723_477_262_856),
    ("ko", 2_318_801_549_902_736_506),
    ("lt", 6_616_993_019_820_292_612),
    ("ms", 8_725_213_074_702_758_357),
    ("my", 5_878_366_857_829_717_854),
    ("nl", 8_806_584_878_017_283_070),
    ("no", 658_094_791_818_840_145),
    ("pl", 3_424_129_970_076_446_950),
    ("pt", 1_175_733_226_931_421_436),
    ("pt-BR", 1_801_818_749_249_438_203),
    ("ro", 3_521_781_910_117_236_684),
    ("ru", 4_523_578_822_361_273_107),
    ("sr", 7_943_943_413_330_038_950),
    ("sv", 177_006_754_367_946_630),
    ("th", 4_874_858_885_982_729_257),
    ("tr", 587_389_454_352_776_298),
    ("uk", 5_142_620_970_762_265_125),
    ("vi", 5_943_829_719_597_742_970),
    ("zh-Hans", 3_362_126_562_887_981_589),
    ("zh-Hant", 4_802_499_564_814_580_209),
];
const PAGE_SIZE: i64 = 24;
const CHAPTER_PAGE_SIZE: i64 = 100;
const MAX_RESULTS: i64 = 10_000;
const SESSION_CACHE_SIZE: usize = 10;
const PREF_CONTENT_RATING: &str = "content_rating";
const PREF_CONTENT_RATING_SUMMARY: &str = "Shown in popular, latest and search";
const DEFAULT_CONTENT_RATINGS: &[&str] = &["safe", "suggestive"];

const SORT_POSITION: i32 = 0;
const STATUS_POSITION: i32 = 1;
const FORMAT_POSITION: i32 = 2;
const DEMOGRAPHIC_POSITION: i32 = 3;
const RATING_POSITION: i32 = 4;
const TAGS_POSITION: i32 = 5;

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Relevance", "relevance"),
    ("Popular", "popular"),
    ("Latest", "latest"),
    ("Title", "title"),
];
const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Any", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("Hiatus", "hiatus"),
    ("Cancelled", "cancelled"),
    ("Unknown", "unknown"),
];
const FORMAT_OPTIONS: &[(&str, &str)] = &[
    ("Any", ""),
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Webtoon", "webtoon"),
];
const DEMOGRAPHICS: &[(&str, &str)] = &[
    ("Shounen", "shounen"),
    ("Shoujo", "shoujo"),
    ("Seinen", "seinen"),
    ("Josei", "josei"),
];
const CONTENT_RATINGS: &[(&str, &str)] = &[
    ("Safe", "safe"),
    ("Suggestive", "suggestive"),
    ("Erotica", "erotica"),
    ("Pornographic", "pornographic"),
];
const SITE_LANGUAGES: &[(&str, &str)] = &[
    ("es-419", "es-la"),
    ("fil", "tl"),
    ("pt-BR", "pt-br"),
    ("zh-Hans", "zh"),
    ("zh-Hant", "zh-hk"),
];

pub struct Comicomoe {
    info: SourceInfo,
    net: Net,
    rate: RateLimit,
    site_language: String,
    content_ratings: Mutex<Vec<String>>,
    sessions: Mutex<Vec<(String, SessionDto)>>,
}

impl Comicomoe {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let site_language = SITE_LANGUAGES
            .iter()
            .find(|(app, _)| *app == lang)
            .map_or(lang, |(_, site)| site)
            .to_owned();
        Self {
            info: SourceInfo {
                id: source_id(lang),
                name: "Comico.moe".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Comico.moe ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            rate: RateLimit::default(),
            site_language,
            content_ratings: Mutex::new(
                DEFAULT_CONTENT_RATINGS
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
            ),
            sessions: Mutex::new(Vec::new()),
        }
    }

    fn selected_ratings(&self) -> Vec<String> {
        self.content_ratings
            .lock()
            .map_or_else(|_| Vec::new(), |ratings| ratings.clone())
    }

    fn rating_defaults(&self) -> Vec<bool> {
        let selected = self.selected_ratings();
        CONTENT_RATINGS
            .iter()
            .map(|(_, value)| selected.iter().any(|rating| rating == value))
            .collect()
    }

    fn preference_list(&self) -> Vec<Preference> {
        let entries = CONTENT_RATINGS.iter().map(|(label, _)| (*label).to_owned());
        vec![Preference::MultiSelectListPreference {
            key: Some(PREF_CONTENT_RATING.to_owned()),
            title: Some("Content rating".to_owned()),
            summary: Some(PREF_CONTENT_RATING_SUMMARY.to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.selected_ratings()),
            default: Some(
                DEFAULT_CONTENT_RATINGS
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
            ),
            dialog_title: None,
            dialog_message: None,
            entries: entries.collect(),
            entry_values: CONTENT_RATINGS
                .iter()
                .map(|(_, value)| (*value).to_owned())
                .collect(),
        }]
    }

    fn filter_list(&self) -> Vec<Filter> {
        let defaults = self.rating_defaults();
        vec![
            select_filter("Sort", SORT_OPTIONS),
            select_filter("Status", STATUS_OPTIONS),
            select_filter("Format", FORMAT_OPTIONS),
            Filter::Group {
                name: "Demographic".to_owned(),
                filters: DEMOGRAPHICS
                    .iter()
                    .map(|(label, _)| check_box(label, false))
                    .collect(),
            },
            Filter::Group {
                name: "Content rating".to_owned(),
                filters: CONTENT_RATINGS
                    .iter()
                    .zip(defaults)
                    .map(|((label, _), checked)| check_box(label, checked))
                    .collect(),
            },
            Filter::Text {
                name: "Comick tags (comma-separated)".to_owned(),
                default: String::new(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "Tap 'Reset' to load filters".to_owned(),
            },
        ]
    }

    fn search_query(&self, query: &str, filters: &[FilterChange]) -> Query {
        let text = query.trim();
        let mut params = Query::source();
        if !text.is_empty() {
            params.push("q", text);
        }
        let sort_index = select_index(filters, SORT_POSITION, SORT_OPTIONS.len());
        params.push("sort", option_value(SORT_OPTIONS, sort_index));
        push_non_empty(
            &mut params,
            "status",
            option_value(
                STATUS_OPTIONS,
                select_index(filters, STATUS_POSITION, STATUS_OPTIONS.len()),
            ),
        );
        push_non_empty(
            &mut params,
            "format",
            option_value(
                FORMAT_OPTIONS,
                select_index(filters, FORMAT_POSITION, FORMAT_OPTIONS.len()),
            ),
        );
        let demographics = group_states(
            filters,
            DEMOGRAPHIC_POSITION,
            vec![false; DEMOGRAPHICS.len()],
        );
        push_checked(&mut params, "demographic", DEMOGRAPHICS, &demographics);
        let ratings = group_states(filters, RATING_POSITION, self.rating_defaults());
        push_checked(&mut params, "contentRating", CONTENT_RATINGS, &ratings);
        for tag in comick_tags(filters) {
            params.push("comickTags", tag);
        }
        if text.is_empty() && sort_index == 0 {
            params.set("sort", "popular");
        }
        params
    }
}

fn source_id(lang: &str) -> i64 {
    SOURCE_IDS
        .iter()
        .find(|(code, _)| *code == lang)
        .map_or(0, |(_, id)| *id)
}

fn select_filter(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

fn check_box(label: &str, default: bool) -> Filter {
    Filter::CheckBox {
        name: label.to_owned(),
        default,
    }
}

fn option_value(options: &[(&str, &'static str)], index: usize) -> &'static str {
    options.get(index).map_or("", |(_, value)| value)
}

fn select_index(filters: &[FilterChange], position: i32, count: usize) -> usize {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|index| *index < count)
        .unwrap_or(0)
}

fn group_states(filters: &[FilterChange], position: i32, mut states: Vec<bool>) -> Vec<bool> {
    for change in filters.iter().filter(|change| change.position == position) {
        if let Some(inner) = change.group_change.as_deref()
            && let Ok(index) = usize::try_from(inner.position)
            && let Some(state) = states.get_mut(index)
            && let Some(checked) = inner.check_box_state
        {
            *state = checked;
        }
    }
    states
}

fn comick_tags(filters: &[FilterChange]) -> Vec<String> {
    let text = filters
        .iter()
        .rev()
        .find(|change| change.position == TAGS_POSITION)
        .and_then(|change| change.text_state.clone())
        .unwrap_or_default();
    text.split(',')
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .map(str::to_owned)
        .collect()
}

fn push_non_empty(params: &mut Query, key: &str, value: &str) {
    if !value.is_empty() {
        params.push(key, value);
    }
}

fn push_checked(params: &mut Query, key: &str, options: &[(&str, &str)], checked: &[bool]) {
    for (state, (_, value)) in checked.iter().zip(options) {
        if *state {
            params.push(key, value);
        }
    }
}

fn absolute_url(query: &str) -> Option<Url> {
    Url::parse(query.trim())
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

#[async_trait]
impl Source for Comicomoe {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(self.filter_list())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preference_list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Multi(values) = value
            && let Ok(mut ratings) = self.content_ratings.lock()
        {
            *ratings = values;
        }
        Ok(self.preference_list())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut query = Query::source();
        query.push("sort", "popular");
        for rating in self.selected_ratings() {
            query.push("contentRating", rating);
        }
        self.browse(page, query).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.latest_page(page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        match absolute_url(query) {
            Some(url) => self.search_by_url(&url).await,
            None => self.browse(page, self.search_query(query, filters)).await,
        }
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = manga.url.clone();
        let manga = if fetch_details {
            self.manga_details(&id).await?
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            self.chapter_list(&id).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga
            .map(|manga| site_path(&["manga", manga.url.as_str()]))
            .transpose()?;
        let chapter_urls = chapters
            .iter()
            .map(|chapter| site_path(&["reader", chapter.url.as_str()]).map(Some))
            .collect::<Result<_, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.load_pages(&chapter.url).await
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
        let fetched = self.fetch_page(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.send(Request::get(url)).await?.into_fetched())
    }
}
