mod dto;
#[cfg(target_arch = "wasm32")]
mod wasm;
mod zip;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde_json::Map;
use tokio::sync::mpsc::Sender;

use crate::dto::{
    CatalogDto, CatalogSeriesDto, ImageRequest, LibraryDto, LibrarySeriesDetailDto, MokuroDto,
    SeriesDetailDto, VolumeDto,
};
use crate::zip::{Entry, MAX_EOCD_SEARCH};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mokuro.moe";
const READER_URL: &str = "https://reader.mokuro.app";
const SOURCE_ID: i64 = 3_707_487_231_227_345_638;
const TITLE_LANG_PREF: &str = "mokuro_title_lang";
const TITLE_LANG_DEFAULT: &str = "native";
const PREF_USE_LATEST_VOLUME_COVER: &str = "pref_use_latest_volume_cover";
const PREF_USE_LATEST_VOLUME_COVER_DEFAULT: bool = false;
const TAGS: [&str; 10] = [
    "All",
    "Colored",
    "Colored, Upscaled",
    "Full Colour version, upscaled",
    "HD Scan",
    "ReMaster Edition",
    "Semi-Colored",
    "Upscale",
    "Upscaled",
    "Webcomic",
];

pub struct Mokuro {
    info: SourceInfo,
    net: Net,
    title_lang: Mutex<String>,
    use_latest_volume_cover: Mutex<bool>,
}

impl Mokuro {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Mokuro".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: "Mokuro (JA)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            title_lang: Mutex::new(TITLE_LANG_DEFAULT.to_owned()),
            use_latest_volume_cover: Mutex::new(PREF_USE_LATEST_VOLUME_COVER_DEFAULT),
        }
    }

    fn api_base() -> String {
        format!("{BASE_URL}/catalog/api")
    }

    fn title_lang(&self) -> String {
        self.title_lang
            .lock()
            .map_or_else(|_| TITLE_LANG_DEFAULT.to_owned(), |value| value.clone())
    }

    fn uses_latest_cover(&self) -> bool {
        self.use_latest_volume_cover
            .lock()
            .is_ok_and(|value| *value)
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn get_catalog(&self) -> Result<CatalogDto, SourceError> {
        self.get_json(format!("{BASE_URL}/mokuro-reader/catalog.json"))
            .await
    }

    async fn get_series_detail(&self, series: &str) -> Result<SeriesDetailDto, SourceError> {
        self.get_json(format!(
            "{BASE_URL}/mokuro-reader/{}/series.json",
            encode_component(series)
        ))
        .await
    }

    async fn cover_index(&self) -> Result<CoverIndex, SourceError> {
        let library: LibraryDto = self
            .get_json(format!("{}/library", Self::api_base()))
            .await?;
        Ok(CoverIndex::new(&library.series))
    }

    async fn resolve_cover(&self, series: &str) -> Result<Option<String>, SourceError> {
        if self.uses_latest_cover() {
            let detail: LibrarySeriesDetailDto = self
                .get_json(format!(
                    "{}/series?name={}",
                    Self::api_base(),
                    encode_component(series)
                ))
                .await?;
            if let Some(cover) = detail
                .volumes
                .iter()
                .rev()
                .find_map(|volume| volume.cover.as_deref())
            {
                return Ok(Some(cover_url(cover)));
            }
        }
        Ok(self.cover_index().await?.url_for(series))
    }

    async fn page_list_for(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (series, volume) = split_chapter_url(&chapter.url)?;
        let mokuro_url = format!(
            "{BASE_URL}/mokuro-reader/{}/{}.mokuro",
            encode_component(series),
            encode_component(volume)
        );
        let response = self.net.send(Request::get(&mokuro_url)).await?.success()?;
        let mokuro: MokuroDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let cbz_url = format!("{}.cbz", mokuro_url.trim_end_matches(".mokuro"));
        let directory = self.zip_directory(&cbz_url).await?;
        let by_name: HashMap<&str, &Entry> = directory
            .iter()
            .map(|entry| (entry.name.as_str(), entry))
            .collect();
        let mut pages = Vec::with_capacity(mokuro.pages.len());
        for (index, page) in mokuro.pages.iter().enumerate() {
            let entry = by_name.get(page.img_path.as_str()).ok_or_else(|| {
                SourceError::Other(format!("Entry not found in CBZ: {}", page.img_path))
            })?;
            let request = ImageRequest {
                name: page.img_path.clone(),
                offset: entry.local_header_offset,
                compressed_size: entry.compressed_size,
                method: entry.method,
            };
            let data = serde_json::to_string(&request)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{cbz_url}#{data}")),
                music_key: None,
            });
        }
        Ok(pages)
    }

    async fn zip_directory(&self, url: &str) -> Result<Vec<Entry>, SourceError> {
        let request = Request::get(url).header("Range", format!("bytes=-{MAX_EOCD_SEARCH}"));
        let response = self.net.send(request).await?;
        if response.code != 206 {
            return Err(SourceError::Other(format!(
                "Range request answered with {}, not 206",
                response.code
            )));
        }
        let total = response
            .header("content-range")
            .and_then(|value| value.rsplit('/').next())
            .and_then(|value| value.trim().parse::<i64>().ok())
            .ok_or_else(|| SourceError::Other("Missing or invalid Content-Range".to_owned()))?;
        let location = zip::locate(&response.body, total)?;
        let cd = if let Some(bytes) = location.bytes {
            bytes
        } else {
            let request = Request::get(url).header(
                "Range",
                format!("bytes={}-{}", location.range_start, location.range_end - 1),
            );
            let response = self.net.send(request).await?;
            if response.code != 206 {
                return Err(SourceError::Other(format!(
                    "Range request answered with {}, not 206",
                    response.code
                )));
            }
            response.body
        };
        let _ = location.cd_offset;
        zip::parse_directory(&cd, location.zip_start)
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![
            Preference::ListPreference {
                key: Some(TITLE_LANG_PREF.to_owned()),
                title: Some("Display title language".to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(self.title_lang()),
                default: Some(TITLE_LANG_DEFAULT.to_owned()),
                entries: ["Native", "English", "Romaji", "Folder name"]
                    .iter()
                    .map(|entry| (*entry).to_owned())
                    .collect(),
                entry_values: ["native", "english", "romaji", "folder"]
                    .iter()
                    .map(|entry| (*entry).to_owned())
                    .collect(),
            },
            Preference::SwitchPreference {
                key: Some(PREF_USE_LATEST_VOLUME_COVER.to_owned()),
                title: Some("Use latest volume cover".to_owned()),
                summary: Some(
                    "Show the newest volume's cover instead of the first volume's.".to_owned(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(self.uses_latest_cover()),
                default: PREF_USE_LATEST_VOLUME_COVER_DEFAULT,
            },
        ]
    }
}

fn split_chapter_url(url: &str) -> Result<(&str, &str), SourceError> {
    url.split_once('|')
        .ok_or_else(|| SourceError::Other("invalid chapter url".to_owned()))
}

struct CoverIndex {
    covers: HashMap<String, String>,
}

impl CoverIndex {
    fn new(series: &[crate::dto::LibrarySeriesDto]) -> Self {
        let mut covers = HashMap::with_capacity(series.len());
        for entry in series {
            if let Some(cover) = entry.cover.as_deref() {
                covers
                    .entry(entry.name.to_lowercase())
                    .or_insert_with(|| cover.to_owned());
            }
        }
        Self { covers }
    }

    fn url_for(&self, series: &str) -> Option<String> {
        self.covers
            .get(&series.to_lowercase())
            .map(|cover| cover_url(cover))
    }
}

fn cover_url(cover: &str) -> String {
    format!(
        "{}/cover?path={}",
        Mokuro::api_base(),
        encode_component(cover)
    )
}

fn encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn java_url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'*' | b'_') {
            out.push(char::from(byte));
        } else if byte == b' ' {
            out.push('+');
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn bracket_stripped(value: &str) -> Option<&str> {
    let mut chars = value.chars();
    let first = chars.next()?;
    let last = value.chars().last()?;
    let pair = match first {
        '(' => ')',
        '[' => ']',
        '（' => '）',
        '【' => '】',
        _ => return None,
    };
    if value.chars().count() <= 1 || last != pair {
        return None;
    }
    let inner_len = value.len() - first.len_utf8() - last.len_utf8();
    value
        .get(first.len_utf8()..first.len_utf8() + inner_len)
        .map(str::trim)
}

fn display_title(series: &CatalogSeriesDto, pref: &str) -> String {
    let titles = series.titles.as_ref();
    let base = match pref {
        "english" => titles
            .and_then(|titles| titles.english.clone())
            .or_else(|| titles.and_then(|titles| titles.romaji.clone()))
            .or_else(|| titles.and_then(|titles| titles.native.clone()))
            .unwrap_or_else(|| series.series_title.clone()),
        "romaji" => titles
            .and_then(|titles| titles.romaji.clone())
            .or_else(|| titles.and_then(|titles| titles.english.clone()))
            .or_else(|| titles.and_then(|titles| titles.native.clone()))
            .unwrap_or_else(|| series.series_title.clone()),
        "folder" => series.series_title.clone(),
        _ => titles
            .and_then(|titles| titles.native.clone())
            .or_else(|| titles.and_then(|titles| titles.romaji.clone()))
            .or_else(|| titles.and_then(|titles| titles.english.clone()))
            .unwrap_or_else(|| series.series_title.clone()),
    };
    let Some(tag) = series.tag.as_deref().filter(|tag| !tag.trim().is_empty()) else {
        return base;
    };
    let stripped = bracket_stripped(tag).unwrap_or(tag);
    if stripped.is_empty() {
        base
    } else {
        format!("{base} ({stripped})")
    }
}

fn matches(series: &CatalogSeriesDto, query: &str, pref: &str) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    let contains = |text: &str| text.to_lowercase().contains(&query);
    if contains(&display_title(series, pref)) || contains(&series.series_title) {
        return true;
    }
    if let Some(titles) = series.titles.as_ref() {
        for title in [&titles.native, &titles.romaji, &titles.english]
            .into_iter()
            .flatten()
        {
            if contains(title) {
                return true;
            }
        }
    }
    series.synonyms.iter().any(|synonym| contains(synonym))
}

fn to_smanga(series: &CatalogSeriesDto, pref: &str, cover: Option<String>) -> SManga {
    SManga {
        url: series.series_title.clone(),
        title: Some(display_title(series, pref)),
        thumbnail_url: cover,
        ..SManga::default()
    }
}

fn fill_details(manga: &mut SManga, series: &CatalogSeriesDto, pref: &str, cover: Option<String>) {
    manga.title = Some(display_title(series, pref));
    manga.genre.clone_from(&series.tag);
    if cover.is_some() {
        manga.thumbnail_url = cover;
    }
    manga.genres = series.tag.iter().cloned().collect();
    let mut seen = std::collections::HashSet::new();
    manga.alt_titles = series
        .titles
        .iter()
        .flat_map(|t| [&t.english, &t.romaji, &t.native].into_iter().flatten())
        .chain(&series.synonyms)
        .filter(|s| Some(*s) != manga.title.as_ref() && seen.insert(*s))
        .cloned()
        .collect();
    let ids = series.external_ids.as_ref();
    manga.external_links = [
        (
            "AniList",
            ids.and_then(|i| i.anilist)
                .map(|id| format!("https://anilist.co/manga/{id}")),
        ),
        (
            "MyAnimeList",
            ids.and_then(|i| i.mal)
                .map(|id| format!("https://myanimelist.net/manga/{id}")),
        ),
    ]
    .into_iter()
    .filter_map(|(label, url)| {
        url.map(|url| ext_common::api::ExternalLink {
            label: label.into(),
            url,
            language: None,
        })
    })
    .collect();
    manga.trackers =
        ext_common::metadata::parse_trackers(manga.external_links.iter().map(|l| l.url.as_str()));
    manga.description = description(series, manga.title.as_deref().unwrap_or_default());
}

fn description(series: &CatalogSeriesDto, title: &str) -> Option<String> {
    let mut out = String::new();
    let titles = series.titles.as_ref();
    for (label, value) in [
        (
            "English",
            titles.and_then(|titles| titles.english.as_deref()),
        ),
        ("Romaji", titles.and_then(|titles| titles.romaji.as_deref())),
        ("Native", titles.and_then(|titles| titles.native.as_deref())),
    ] {
        if let Some(value) = value.filter(|value| !value.trim().is_empty() && *value != title) {
            let _formatted = writeln!(out, "{label}: {value}");
        }
    }
    if !series.synonyms.is_empty() {
        let _formatted = writeln!(out, "Synonyms: {}", series.synonyms.join(", "));
    }
    let some_id = series
        .external_ids
        .as_ref()
        .is_some_and(|ids| ids.anilist.is_some() || ids.mal.is_some());
    if some_id {
        out.push('\n');
        if let Some(anilist) = series.external_ids.as_ref().and_then(|ids| ids.anilist) {
            let _formatted = writeln!(out, "[AniList](https://anilist.co/manga/{anilist})");
        }
        if let Some(mal) = series.external_ids.as_ref().and_then(|ids| ids.mal) {
            let _formatted = writeln!(out, "[MyAnimeList](https://myanimelist.net/manga/{mal})");
        }
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn chapter_number(name: &str) -> f64 {
    let Some(regex) = CHAPTER_NUMBER_RE.as_ref() else {
        return -1.0;
    };
    regex
        .find_iter(name)
        .last()
        .and_then(|found| found.as_str().parse::<f64>().ok())
        .unwrap_or(-1.0)
}

static CHAPTER_NUMBER_RE: std::sync::LazyLock<Option<regex::Regex>> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"\d+(\.\d+)?").ok());

fn volume_to_chapter(volume: &VolumeDto, series_title: &str) -> SChapter {
    let value = chapter_number(&volume.volume_title);
    SChapter {
        url: format!("{series_title}|{}", volume.volume_title),
        name: volume.volume_title.clone(),
        number: Some(ext_common::metadata::chapter_number_string(
            if value < 0.0 { f64::NAN } else { value },
        )),
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "The legacy chapter number is f32"
        )]
        chapter_number: value as f32,
        scanlator: None,
        date_upload: volume.mokuro_modified.map_or(0, |value| value * 1_000),
        memo: Map::new(),
        ..Default::default()
    }
}

fn content_type(name: &str) -> &'static str {
    match std::path::Path::new(name)
        .extension()
        .and_then(std::ffi::OsStr::to_str)
    {
        Some(extension) if extension.eq_ignore_ascii_case("webp") => "image/webp",
        Some(extension)
            if extension.eq_ignore_ascii_case("jpg") || extension.eq_ignore_ascii_case("jpeg") =>
        {
            "image/jpeg"
        }
        Some(extension) if extension.eq_ignore_ascii_case("png") => "image/png",
        _ => "application/octet-stream",
    }
}

#[async_trait]
impl Source for Mokuro {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Sort {
                name: "Sort".to_owned(),
                values: ["Title", "Latest update", "Catalog order"]
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
                default: Some(SortSelection {
                    index: 0,
                    ascending: true,
                }),
            },
            Filter::Select {
                name: "Tag".to_owned(),
                values: TAGS.iter().map(|tag| (*tag).to_owned()).collect(),
                default: 0,
            },
        ])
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
                if let Ok(mut lang) = self.title_lang.lock() {
                    *lang = text;
                }
            }
            (1, PrefValue::Bool(checked)) => {
                if let Ok(mut flag) = self.use_latest_volume_cover.lock() {
                    *flag = checked;
                }
            }
            _ => {}
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let catalog = self.get_catalog().await?;
        let pref = self.title_lang();
        let covers = self.cover_index().await?;
        let mangas = catalog
            .series
            .iter()
            .map(|series| to_smanga(series, &pref, covers.url_for(&series.series_title)))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let catalog = self.get_catalog().await?;
        let pref = self.title_lang();
        let covers = self.cover_index().await?;
        let mut series: Vec<&CatalogSeriesDto> = catalog.series.iter().collect();
        series.sort_by(|left, right| {
            right
                .updated_at
                .as_deref()
                .unwrap_or_default()
                .cmp(left.updated_at.as_deref().unwrap_or_default())
        });
        let mangas = series
            .into_iter()
            .map(|series| to_smanga(series, &pref, covers.url_for(&series.series_title)))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let catalog = self.get_catalog().await?;
        let pref = self.title_lang();
        if let Some(title) = linked_series(query.trim()) {
            let mangas = catalog
                .series
                .iter()
                .find(|s| s.series_title.to_lowercase() == title.to_lowercase())
                .map(|s| to_smanga(s, &pref, None))
                .into_iter()
                .collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let state = SearchState::from_changes(filters);
        let mut series: Vec<&CatalogSeriesDto> = catalog
            .series
            .iter()
            .filter(|series| query.trim().is_empty() || matches(series, query, &pref))
            .collect();
        if let Some(tag) = TAGS.get(state.tag).filter(|tag| **tag != "All") {
            series.retain(|series| {
                series
                    .tag
                    .as_deref()
                    .is_some_and(|value| value.to_lowercase().contains(&tag.to_lowercase()))
            });
        }
        if state.ascending {
            match state.sort {
                0 => series.sort_by_key(|series| display_title(series, &pref).to_lowercase()),
                1 => series.sort_by_key(|series| series.updated_at.clone().unwrap_or_default()),
                _ => {}
            }
        } else {
            match state.sort {
                0 => {
                    series.sort_by(|left, right| {
                        display_title(right, &pref)
                            .to_lowercase()
                            .cmp(&display_title(left, &pref).to_lowercase())
                    });
                }
                1 => {
                    series.sort_by(|left, right| {
                        right
                            .updated_at
                            .as_deref()
                            .unwrap_or_default()
                            .cmp(left.updated_at.as_deref().unwrap_or_default())
                    });
                }
                _ => series.reverse(),
            }
        }
        let covers = self.cover_index().await?;
        let mangas = series
            .into_iter()
            .map(|series| to_smanga(series, &pref, covers.url_for(&series.series_title)))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let updated = if fetch_details {
            let catalog = self.get_catalog().await?;
            let entry = catalog
                .series
                .iter()
                .find(|series| series.series_title == manga.url)
                .ok_or_else(|| SourceError::Other("Series not found".to_owned()))?;
            let cover = self.resolve_cover(&manga.url).await?;
            let mut updated = manga.clone();
            fill_details(&mut updated, entry, &self.title_lang(), cover);
            updated.initialized = true;
            updated
        } else {
            manga.clone()
        };
        let chapters = if fetch_chapters {
            let detail = self.get_series_detail(&manga.url).await?;
            detail
                .volumes
                .iter()
                .rev()
                .map(|volume| volume_to_chapter(volume, &detail.series_title))
                .collect()
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| {
            format!(
                "{BASE_URL}/catalog#{}",
                java_url_encode(&manga.url).replace('+', "%20")
            )
        });
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            let (series, volume) = split_chapter_url(&chapter.url)?;
            let cbz = format!(
                "{BASE_URL}/mokuro-reader/{}/{}.cbz",
                encode_component(series),
                encode_component(volume)
            );
            chapter_urls.push(Some(format!(
                "{READER_URL}/#/upload?cbz={}",
                java_url_encode(&cbz)
            )));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.page_list_for(chapter).await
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
        let (cbz, fragment) = url
            .split_once('#')
            .ok_or_else(|| SourceError::Other("missing CBZ fragment".to_owned()))?;
        let request: ImageRequest = serde_json::from_str(fragment)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let range = format!(
            "bytes={}-{}",
            request.offset,
            request.offset + 512 + request.compressed_size
        );
        let response = self
            .net
            .send(Request::get(cbz).header("Range", range))
            .await?;
        if response.code != 206 {
            return Err(SourceError::Other(format!(
                "Range request answered with {}, not 206",
                response.code
            )));
        }
        let body = zip::read_entry(&response.body, request.compressed_size, request.method)?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(Fetched {
            content_type: content_type(&request.name).to_owned(),
            body,
        })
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

struct SearchState {
    sort: usize,
    ascending: bool,
    tag: usize,
}

impl SearchState {
    fn from_changes(changes: &[FilterChange]) -> Self {
        let mut state = Self {
            sort: 0,
            ascending: true,
            tag: 0,
        };
        for change in changes {
            match change.position {
                0 => {
                    if let Some(sort) = change.sort_state {
                        state.sort = usize::try_from(sort.index).unwrap_or(0);
                        state.ascending = sort.ascending;
                    }
                }
                1 => {
                    state.tag = change
                        .select_state
                        .and_then(|value| usize::try_from(value).ok())
                        .unwrap_or(0);
                }
                _ => {}
            }
        }
        state
    }
}

fn decode_component(raw: &str) -> Option<String> {
    let mut data = Vec::new();
    let mut bytes = raw.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let hi = char::from(bytes.next()?).to_digit(16)?;
            let lo = char::from(bytes.next()?).to_digit(16)?;
            data.push(u8::try_from(hi * 16 + lo).ok()?);
        } else {
            data.push(byte);
        }
    }
    String::from_utf8(data).ok()
}
fn linked_series(url: &str) -> Option<String> {
    let (path, fragment) = url.split_once('#').unwrap_or((url, ""));
    let link = if let Some(path) = path.strip_prefix(BASE_URL).filter(|s| s.starts_with('/')) {
        if !fragment.is_empty() {
            return decode_component(fragment);
        }
        path.to_owned()
    } else if path
        .strip_prefix(READER_URL)
        .is_some_and(|s| s.starts_with('/'))
    {
        let query = path.split_once('?').map_or("", |(_, q)| q);
        let fragment = decode_component(fragment)?;
        let cbz = fragment
            .split_once("cbz=")
            .map(|(_, v)| v.split('&').next().unwrap_or_default().to_owned())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                query
                    .split('&')
                    .find_map(|q| decode_component(q.strip_prefix("cbz=")?))
            })?;
        let (_, rest) = cbz
            .strip_prefix("https://")
            .or_else(|| cbz.strip_prefix("http://"))?
            .split_once('/')?;
        format!("/{rest}")
    } else {
        return None;
    };
    let title = link
        .strip_prefix("/mokuro-reader/")?
        .split(['/', '?', '#'])
        .next()?;
    decode_component(title).filter(|s| !s.is_empty())
}
#[cfg(test)]
mod tests {
    use super::*;

    fn catalog_series() -> CatalogSeriesDto {
        serde_json::from_str(
            r##"{"series_title":"#Zombie Sagashitemasu","external_ids":{"anilist":150463,"mal":148820},"titles":{"native":"#ゾンビさがしてます","romaji":"#Zombie Sagashitemasu","english":"#ImLookingForZombies"},"synonyms":["#LookingForZombies"],"updated_at":"2026-08-29T03:23:31.889Z"}"##,
        )
        .unwrap()
    }

    #[test]
    fn display_titles_follow_the_preference() {
        let series = catalog_series();
        assert_eq!(display_title(&series, "native"), "#ゾンビさがしてます");
        assert_eq!(display_title(&series, "english"), "#ImLookingForZombies");
        assert_eq!(display_title(&series, "romaji"), "#Zombie Sagashitemasu");
        assert_eq!(display_title(&series, "folder"), "#Zombie Sagashitemasu");
    }

    #[test]
    fn tags_are_appended_with_one_bracket_pair_removed() {
        let mut series = catalog_series();
        series.tag = Some("(Colored)".to_owned());
        assert_eq!(
            display_title(&series, "folder"),
            "#Zombie Sagashitemasu (Colored)"
        );
        series.tag = Some("[【x】]".to_owned());
        assert_eq!(
            display_title(&series, "folder"),
            "#Zombie Sagashitemasu (【x】)"
        );
    }

    #[test]
    fn component_encoding_matches_okhttp() {
        assert_eq!(
            encode_component("#Zombie Sagashitemasu/-01.webp"),
            "%23Zombie%20Sagashitemasu%2F-01.webp"
        );
        assert_eq!(
            encode_component("[水] 恋.webp"),
            "%5B%E6%B0%B4%5D%20%E6%81%8B.webp"
        );
    }

    #[test]
    fn java_url_encoding_double_encodes_the_reader_link() {
        assert_eq!(
            java_url_encode("https://mokuro.moe/mokuro-reader/%23Zombie%20Sagashitemasu/x.cbz"),
            "https%3A%2F%2Fmokuro.moe%2Fmokuro-reader%2F%2523Zombie%2520Sagashitemasu%2Fx.cbz"
        );
    }

    #[test]
    fn linked_series_decodes_each_url_layer_once() {
        assert_eq!(
            linked_series("https://mokuro.moe/catalog#A%2520B").as_deref(),
            Some("A%20B")
        );
        assert_eq!(linked_series("https://reader.mokuro.app/#/upload?cbz=https%3A%2F%2Fmokuro.moe%2Fmokuro-reader%2FA%2520B%2F1.cbz").as_deref(),Some("A B"));
        assert_eq!(
            linked_series("https://mokuro.moe/mokuro-reader/A+B/1.cbz").as_deref(),
            Some("A+B")
        );
    }
    #[test]
    fn chapter_numbers_use_the_last_number_in_the_title() {
        assert_eq!(chapter_number("-Zombie-Sagashitemasu-01"), 1.0);
        assert_eq!(chapter_number("Volume 2 Chapter 12.5"), 12.5);
        assert_eq!(chapter_number("no numbers"), -1.0);
    }

    #[test]
    fn descriptions_skip_lines_equal_to_the_title() {
        let series = catalog_series();
        let description = description(&series, "#ゾンビさがしてます").unwrap();
        assert_eq!(
            description,
            "English: #ImLookingForZombies\nRomaji: #Zombie Sagashitemasu\nSynonyms: #LookingForZombies\n\n[AniList](https://anilist.co/manga/150463)\n[MyAnimeList](https://myanimelist.net/manga/148820)"
        );
    }
}
