mod date;
mod dto;
mod queries;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;

use crate::dto::{ChapterDto, DataDto, Envelope, MangaDto};
use crate::queries::{
    Listing, OrderBy, PAGE_SIZE, common_body, listing_body, manga_body, page_list_body, search_body,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 792_932_060_924_485_302;
const MIRRORS: [&str; 2] = ["https://komiic.com", "https://komiic.cc"];
const MIRROR_HOSTS: [&str; 2] = ["komiic.com", "komiic.cc"];
const PREF_MIRROR: &str = "preferred_mirror";
const PREF_CHAPTER_FILTER: &str = "CHAPTER_FILTER";
const CHAPTER_FILTERS: [(&str, &str); 3] = [
    ("同時顯示卷和章節", "all"),
    ("僅顯示章節", "chapter"),
    ("僅顯示卷", "book"),
];
const SORTS: [(&str, OrderBy); 4] = [
    ("更新", OrderBy::DateUpdated),
    ("本月觀看數（不能篩選類型）", OrderBy::MonthViews),
    ("觀看數", OrderBy::Views),
    ("喜愛數", OrderBy::FavoriteCount),
];
const STATUSES: [(&str, &str); 3] = [("全部", ""), ("連載", "ONGOING"), ("完結", "END")];
const RATINGS: [(&str, Option<i32>); 7] = [
    ("全部", None),
    ("無", Some(0)),
    ("1", Some(1)),
    ("2", Some(2)),
    ("3", Some(3)),
    ("≥4", Some(4)),
    ("5", Some(5)),
];

static CATEGORIES: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

struct Settings {
    mirror: usize,
    chapter_filter: String,
}

pub struct Komiic {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    settings: Mutex<Settings>,
}

impl Komiic {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Komiic".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Komiic ({})", lang.to_uppercase()),
                base_url: Some(MIRRORS[0].to_owned()),
                home_url: Some(MIRRORS[0].to_owned()),
            },
            net,
            _now: now,
            settings: Mutex::new(Settings {
                mirror: 0,
                chapter_filter: "all".to_owned(),
            }),
        }
    }

    fn base_url(&self) -> String {
        self.settings.lock().map_or_else(
            |_| MIRRORS[0].to_owned(),
            |settings| {
                (*MIRRORS
                    .get(settings.mirror.min(MIRRORS.len() - 1))
                    .unwrap_or(&MIRRORS[0]))
                .to_owned()
            },
        )
    }

    fn chapter_filter(&self) -> String {
        self.settings.lock().map_or_else(
            |_| "all".to_owned(),
            |settings| settings.chapter_filter.clone(),
        )
    }

    async fn query<T: serde::de::DeserializeOwned>(&self, body: Vec<u8>) -> Result<T, SourceError> {
        let request = Request::post(format!("{}/api/query", self.base_url()), body)
            .header("Content-Type", "application/json");
        let response = self.net.send(request).await?.success()?;
        let envelope: Envelope<T> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("graphql: {error}")))?;
        if let Some(errors) = envelope.errors.filter(|errors| !errors.is_empty()) {
            let message = errors
                .iter()
                .map(|error| error.message.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            return Err(SourceError::Other(message));
        }
        envelope.data.ok_or_else(|| {
            SourceError::Other("GraphQL response is missing the 'data' field".to_owned())
        })
    }

    async fn mangas_page(&self, page: i32, order_by: OrderBy) -> Result<MangasPage, SourceError> {
        let listing = Listing::new(page, order_by);
        let data: DataDto = self
            .query(common_body(&listing, categories_empty()))
            .await?;
        Ok(parse_listing(&data))
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let (mirror, chapter_filter) = self.settings.lock().map_or_else(
            |_| (0, "all".to_owned()),
            |settings| (settings.mirror, settings.chapter_filter.clone()),
        );
        vec![
            Preference::ListPreference {
                key: Some(PREF_MIRROR.to_owned()),
                title: Some("镜像站点".to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(mirror.to_string()),
                default: Some("0".to_owned()),
                entries: MIRROR_HOSTS.iter().map(|host| (*host).to_owned()).collect(),
                entry_values: (0..MIRRORS.len()).map(|index| index.to_string()).collect(),
            },
            Preference::ListPreference {
                key: Some(PREF_CHAPTER_FILTER.to_owned()),
                title: Some("章節列表顯示".to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(chapter_filter),
                default: Some("all".to_owned()),
                entries: CHAPTER_FILTERS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                entry_values: CHAPTER_FILTERS
                    .iter()
                    .map(|(_, value)| (*value).to_owned())
                    .collect(),
            },
        ]
    }
}

fn categories_empty() -> bool {
    CATEGORIES
        .lock()
        .is_ok_and(|categories| categories.is_empty())
}

fn category_snapshot() -> Vec<(String, String)> {
    CATEGORIES
        .lock()
        .map_or_else(|_| Vec::new(), |categories| categories.clone())
}

fn parse_listing(data: &DataDto) -> MangasPage {
    if let Some(all) = &data.all_category
        && let Ok(mut categories) = CATEGORIES.lock()
    {
        *categories = all
            .iter()
            .map(|item| (item.id.clone(), item.name.clone()))
            .collect();
    }
    let listing = data.listing();
    let count = listing.map_or(0, Vec::len);
    let mangas: Vec<SManga> = listing.map_or_else(Vec::new, |comics| {
        comics.iter().map(MangaDto::to_smanga).collect()
    });
    let has_next_page = count == usize::try_from(PAGE_SIZE).unwrap_or(usize::MAX);
    MangasPage {
        mangas,
        has_next_page,
    }
}

fn select_index(changes: &[FilterChange], position: i32) -> Option<usize> {
    changes
        .iter()
        .filter(|change| change.position == position)
        .find_map(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}

fn selected_categories(changes: &[FilterChange]) -> Vec<String> {
    let categories = category_snapshot();
    let mut selected = vec![false; categories.len()];
    for change in changes.iter().filter(|change| change.position == 1) {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(value) = inner.check_box_state
            && let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = selected.get_mut(index)
        {
            *slot = value;
        }
    }
    categories
        .iter()
        .zip(selected)
        .filter(|(_, checked)| *checked)
        .map(|((id, _), _)| id.clone())
        .collect()
}

fn filter_list() -> Vec<Filter> {
    let categories = category_snapshot();
    let mut filters = vec![Filter::Header {
        name: "篩選條件（搜索關鍵字時無效）".to_owned(),
    }];
    if categories.is_empty() {
        filters.push(Filter::Header {
            name: "點擊“重設”載入類型".to_owned(),
        });
    } else {
        filters.push(Filter::Group {
            name: "類型（篩選同時包含全部所選標簽的漫畫）".to_owned(),
            filters: categories
                .iter()
                .map(|(_, name)| Filter::CheckBox {
                    name: name.clone(),
                    default: false,
                })
                .collect(),
        });
    }
    filters.push(Filter::Select {
        name: "排序".to_owned(),
        values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
        default: 0,
    });
    filters.push(Filter::Select {
        name: "狀態".to_owned(),
        values: STATUSES
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    });
    filters.push(Filter::Select {
        name: "色氣程度".to_owned(),
        values: RATINGS
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    });
    filters
}

#[async_trait]
impl Source for Komiic {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        match (position, value) {
            (0, PrefValue::Text(text)) => {
                let index = text.parse::<usize>().unwrap_or(0).min(MIRRORS.len() - 1);
                if let Ok(mut settings) = self.settings.lock() {
                    settings.mirror = index;
                }
            }
            (1, PrefValue::Text(text)) => {
                if let Ok(mut settings) = self.settings.lock() {
                    settings.chapter_filter = text;
                }
            }
            _ => {}
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.mangas_page(page, OrderBy::MonthViews).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.mangas_page(page, OrderBy::DateUpdated).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            let data: DataDto = self.query(search_body(query, categories_empty())).await?;
            return Ok(parse_listing(&data));
        }
        let order_by = select_index(changes, 2).map_or(OrderBy::DateUpdated, |index| {
            SORTS
                .get(index)
                .map_or(OrderBy::DateUpdated, |(_, order)| *order)
        });
        let status = select_index(changes, 3)
            .and_then(|index| STATUSES.get(index))
            .map_or("", |(_, status)| *status);
        let sexy_level = select_index(changes, 4)
            .and_then(|index| RATINGS.get(index))
            .and_then(|(_, level)| *level);
        let listing = Listing::new(page, order_by)
            .status(status)
            .sexy_level(sexy_level)
            .category_id(selected_categories(changes));
        let data: DataDto = self
            .query(listing_body(&listing, categories_empty()))
            .await?;
        Ok(parse_listing(&data))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = manga.url.rsplit('/').next().unwrap_or_default().to_owned();
        let data: DataDto = self
            .query(manga_body(&id, fetch_details, fetch_chapters))
            .await?;
        let manga = if fetch_details {
            data.comic_by_id
                .as_ref()
                .ok_or_else(|| SourceError::Other("missing comicById".to_owned()))?
                .to_smanga()
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            let mut raw: Vec<ChapterDto> = data
                .chapters_by_comic_id
                .ok_or_else(|| SourceError::Other("missing chaptersByComicId".to_owned()))?;
            match self.chapter_filter().as_str() {
                "chapter" => raw.retain(|chapter| chapter.kind == "chapter"),
                "book" => raw.retain(|chapter| chapter.kind == "book"),
                _ => {}
            }
            raw.sort_by(|left, right| {
                right
                    .kind
                    .cmp(&left.kind)
                    .then_with(|| compare_serials(&left.serial, &right.serial))
            });
            raw.iter()
                .map(|chapter| chapter.to_schapter(&manga.url))
                .collect()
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
        let base = self.base_url();
        let manga_url = manga.map(|manga| format!("{base}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}{}/images/all", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let id = chapter
            .url
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_owned();
        let data: DataDto = self.query(page_list_body(&id, categories_empty())).await?;
        let images = data
            .images_by_chapter_id
            .ok_or_else(|| SourceError::Other("missing imagesByChapterId".to_owned()))?;
        let base = self.base_url();
        Ok(images
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: format!("{base}{}/page/{}", chapter.url, index + 1),
                image_url: Some(format!("{base}/api/image/{}", image.kid)),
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
        let request = Request::get(url)
            .header("Accept", "*/*")
            .header("Referer", page.url.clone());
        let response = self.net.send(request).await?;
        if response.code == 402 {
            return Err(SourceError::Other(
                "今日圖片讀取次數已達上限，請登录或明天再來！".to_owned(),
            ));
        }
        let fetched = response.success()?.into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }
}

fn compare_serials(left: &str, right: &str) -> std::cmp::Ordering {
    let left = left.parse::<f32>().ok();
    let right = right.parse::<f32>().ok();
    match (left, right) {
        (Some(left), Some(right)) => right
            .partial_cmp(&left)
            .unwrap_or(std::cmp::Ordering::Equal),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_chapters_by_type_then_serial_descending() {
        assert_eq!(compare_serials("12", "3"), std::cmp::Ordering::Less);
        assert_eq!(compare_serials("3", "12"), std::cmp::Ordering::Greater);
        assert_eq!(compare_serials("3", "3"), std::cmp::Ordering::Equal);
    }

    #[test]
    fn reads_select_states_by_position() {
        let changes = [FilterChange {
            position: 3,
            select_state: Some(2),
            ..FilterChange::default()
        }];
        assert_eq!(select_index(&changes, 3), Some(2));
        assert_eq!(select_index(&changes, 2), None);
    }

    #[test]
    fn mirrors_are_hosts() {
        let preferences = {
            let source = Komiic::new("zh", Net::Tape(std::path::PathBuf::new()), Arc::new(|| 0));
            source.build_preferences()
        };
        match preferences.first().unwrap() {
            Preference::ListPreference { entries, .. } => {
                assert_eq!(
                    entries,
                    &vec!["komiic.com".to_owned(), "komiic.cc".to_owned()]
                );
            }
            Preference::SwitchPreference { .. }
            | Preference::CheckBoxPreference { .. }
            | Preference::EditTextPreference { .. }
            | Preference::MultiSelectListPreference { .. } => panic!("unexpected preference"),
        }
    }
}
