#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use aes::Aes128;
use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use cbc::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://wings.sbs";
const SOURCE_ID: i64 = 9_191_177_608_229_286_435;
const CDN_URL: &str = "https://wings.sbs/images/projcoverjpeg/";
const GOOGLE_DRIVE_FIRST: &str = "https://www.googleapis.com/drive/v3/files?q=\"";
const GOOGLE_DRIVE_SECOND: &str = "\"+in+parents&key=AIzaSyDDWjOHN1UPcafkwyJLO7fX1gmVyntIozs&orderBy=name_natural&fields=files(id,name,imageMediaMetadata)&pageSize=250";
const IMGUR_FIRST: &str = "https://api.imgur.com/3/album/";
const IMGUR_SECOND: &str = "/images";
const IMGUR_CLIENT_ID: &str = "227a2add62d2c9c";
const AES_KEY: &str = "YX+1nM4KgfaYwNE3/MPcTg==";
const AES_IV: &str = "279GjT2Xu9LZBkI4zLzIAg==";
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const CANCELLED: i32 = 5;
const LICENSED: i32 = 3;

const STATUSES: [(&str, &str); 5] = [
    ("All", ""),
    ("Current", "current"),
    ("Complete", "complete"),
    ("Dropped", "dropped"),
    ("Licensed", "licensed"),
];

const SORT_VALUES: [&str; 2] = ["Name", "Last Updated"];

#[derive(Clone, Deserialize)]
struct EntryDto {
    series: String,
    timestamp: String,
    num: i32,
    #[serde(rename = "chname")]
    chapter_name: String,
    #[serde(rename = "AlbumID")]
    album_id: String,
    #[serde(rename = "projectname")]
    project_name: String,
    #[serde(rename = "projectdesc")]
    project_desc: String,
    #[serde(rename = "projectaltname")]
    alt_name: String,
    #[serde(rename = "projectauthor")]
    project_author: String,
    #[serde(rename = "projectartist")]
    project_artist: String,
    #[serde(rename = "projectthumb")]
    project_thumb: String,
    #[serde(rename = "projectstatus")]
    project_status: String,
    #[serde(rename = "projecttags")]
    project_tags: String,
}

impl EntryDto {
    fn to_smanga(&self) -> SManga {
        let mut description = String::new();
        if !self.project_desc.is_empty() {
            description.push_str(&self.project_desc);
        }
        if !self.alt_name.is_empty() {
            description.push_str("\n\nAlternative name: ");
            description.push_str(&self.alt_name);
        }
        SManga {
            url: format!("/projects?n={}", self.project_name),
            title: Some(self.series.clone()),
            thumbnail_url: Some(format!("{CDN_URL}{}", self.project_thumb)),
            author: non_empty(&self.project_author),
            artist: non_empty(&self.project_artist),
            alt_titles: non_empty(&self.alt_name).into_iter().collect(),
            genres: self
                .project_tags
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
            description: Some(description),
            genre: non_empty(&self.project_tags).map(|tags| tags.replace(',', ", ")),
            status: parse_status(&self.project_status),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            ..SManga::default()
        }
    }

    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "SChapter.chapter_number is f32 (ADR-010)"
    )]
    fn to_schapter(&self) -> SChapter {
        SChapter {
            url: format!("/read?series={}&num={}", self.project_name, self.num),
            name: self.chapter_name.clone(),
            number: Some(self.num.to_string()),
            chapter_number: self.num as f32,
            scanlator: None,
            date_upload: self
                .timestamp
                .parse::<i64>()
                .ok()
                .and_then(|seconds| seconds.checked_mul(1000))
                .unwrap_or(0),
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }

    fn timestamp_value(&self) -> i64 {
        self.timestamp.parse::<i64>().unwrap_or(i64::MAX)
    }
}

#[derive(Deserialize)]
struct GoogleDriveResponseDto {
    files: Vec<GoogleDriveFileDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoogleDriveFileDto {
    id: String,
    name: String,
    image_media_metadata: GoogleDriveMetadataDto,
}

#[derive(Deserialize)]
struct GoogleDriveMetadataDto {
    width: i32,
}

#[derive(Deserialize)]
struct ImgurResponseDto {
    data: Vec<ImgurDataDto>,
}

#[derive(Deserialize)]
struct ImgurDataDto {
    link: String,
}

pub struct SunshineButterflyScans {
    info: SourceInfo,
    net: Net,
    chapters: Mutex<Option<Vec<Vec<EntryDto>>>>,
}

impl SunshineButterflyScans {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Sunshine Butterfly Scans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Sunshine Butterfly Scans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            chapters: Mutex::new(None),
        }
    }

    fn cached_chapters(&self) -> Option<Vec<Vec<EntryDto>>> {
        self.chapters.lock().ok().and_then(|guard| guard.clone())
    }

    fn store_chapters(&self, chapters: Vec<Vec<EntryDto>>) {
        if let Ok(mut guard) = self.chapters.lock() {
            *guard = Some(chapters);
        }
    }

    async fn chapters_data(&self) -> Result<Vec<Vec<EntryDto>>, SourceError> {
        if let Some(chapters) = self.cached_chapters() {
            return Ok(chapters);
        }
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/json/chapters.json")))
            .await?
            .success()?;
        let entries: Vec<EntryDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let groups = group_entries(entries);
        self.store_chapters(groups.clone());
        Ok(groups)
    }

    fn by_series(mut groups: Vec<Vec<EntryDto>>) -> Vec<Vec<EntryDto>> {
        groups.sort_by_key(|group| group.first().map(|entry| entry.series.clone()));
        groups
    }

    fn by_timestamp(mut groups: Vec<Vec<EntryDto>>) -> Vec<Vec<EntryDto>> {
        groups.sort_by_key(|group| std::cmp::Reverse(group.first().map(EntryDto::timestamp_value)));
        groups
    }

    fn find_group<'a>(
        groups: &'a [Vec<EntryDto>],
        name: &str,
    ) -> Result<&'a Vec<EntryDto>, SourceError> {
        groups
            .iter()
            .find(|group| {
                group
                    .first()
                    .is_some_and(|entry| entry.project_name == name)
            })
            .ok_or_else(|| {
                SourceError::Other(
                    "Collection contains no element matching the predicate.".to_owned(),
                )
            })
    }

    async fn fetch_page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let groups = self.chapters_data().await?;
        let target = chapter
            .url
            .split_once("series=")
            .map_or("", |(_, rest)| rest);
        let entry = groups
            .iter()
            .flatten()
            .find(|entry| format!("{}&num={}", entry.project_name, entry.num) == target)
            .ok_or_else(|| {
                SourceError::Other(
                    "Collection contains no element matching the predicate.".to_owned(),
                )
            })?;
        let decrypted = decrypt_album(&entry.album_id)?;
        let is_google_drive = decrypted.chars().count() > 10;
        let url = if is_google_drive {
            format!("{GOOGLE_DRIVE_FIRST}{decrypted}{GOOGLE_DRIVE_SECOND}")
        } else {
            format!("{IMGUR_FIRST}{decrypted}{IMGUR_SECOND}")
        };
        let mut request = Request::get(&url);
        if let Some(host) = url::Url::parse(&url)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
        {
            request = request.header("Host", host);
        }
        if !is_google_drive {
            request = request.header("Authorization", format!("Client-ID {IMGUR_CLIENT_ID}"));
        }
        let response = self.net.send(request).await?.success()?;
        if is_google_drive {
            let dto: GoogleDriveResponseDto = serde_json::from_slice(&response.body)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            let mut files = dto.files;
            files.sort_by(|left, right| left.name.cmp(&right.name));
            Ok(files
                .iter()
                .enumerate()
                .map(|(index, file)| Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(format!(
                        "https://lh3.googleusercontent.com/d/{}=w{}",
                        file.id, file.image_media_metadata.width
                    )),
                    music_key: None,
                })
                .collect())
        } else {
            let dto: ImgurResponseDto = serde_json::from_slice(&response.body)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            Ok(dto
                .data
                .iter()
                .enumerate()
                .map(|(index, data)| Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(data.link.clone()),
                    music_key: None,
                })
                .collect())
        }
    }

    fn build_filters() -> Vec<Filter> {
        vec![
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Sort {
                name: "Sort by".to_owned(),
                values: SORT_VALUES
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
                default: Some(ext_common::api::SortSelection {
                    index: 0,
                    ascending: false,
                }),
            },
        ]
    }
}

fn group_entries(entries: Vec<EntryDto>) -> Vec<Vec<EntryDto>> {
    let mut groups: Vec<Vec<EntryDto>> = Vec::new();
    for entry in entries {
        if let Some(group) = groups.iter_mut().find(|group| {
            group
                .first()
                .is_some_and(|first| first.series == entry.series)
        }) {
            group.push(entry);
        } else {
            groups.push(vec![entry]);
        }
    }
    for group in &mut groups {
        group.sort_by_key(|entry| std::cmp::Reverse(entry.num));
    }
    groups
}

fn non_empty(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_owned())
}

fn parse_status(status: &str) -> i32 {
    match status {
        "current" => ONGOING,
        "complete" => COMPLETED,
        "dropped" => CANCELLED,
        "licensed" => LICENSED,
        _ => 0,
    }
}

fn decrypt_album(album: &str) -> Result<String, SourceError> {
    let mut ciphertext = STANDARD
        .decode(album)
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let key = STANDARD
        .decode(AES_KEY)
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let iv = STANDARD
        .decode(AES_IV)
        .map_err(|error| SourceError::Other(error.to_string()))?;
    let cipher = cbc::Decryptor::<Aes128>::new_from_slices(&key, &iv)
        .map_err(|error| SourceError::Other(format!("invalid key or iv: {error}")))?;
    let plaintext = cipher
        .decrypt_padded::<Pkcs7>(&mut ciphertext)
        .map_err(|error| SourceError::Other(format!("decryption failed: {error}")))?;
    Ok(String::from_utf8_lossy(plaintext).into_owned())
}

#[async_trait]
impl Source for SunshineButterflyScans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Self::build_filters())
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
        let groups = Self::by_series(self.chapters_data().await?);
        Ok(MangasPage {
            mangas: groups
                .iter()
                .filter_map(|group| group.first().map(EntryDto::to_smanga))
                .collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let groups = Self::by_timestamp(self.chapters_data().await?);
        Ok(MangasPage {
            mangas: groups
                .iter()
                .filter_map(|group| group.first().map(EntryDto::to_smanga))
                .collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let status = status_value(filters).unwrap_or_default();
        let (sort_index, ascending) = sort_selection(filters);
        let groups = self.chapters_data().await?;
        let mut sorted = if SORT_VALUES.get(sort_index) == Some(&"Name") {
            Self::by_series(groups)
        } else {
            Self::by_timestamp(groups)
        };
        let lowered = query.to_lowercase();
        sorted.retain(|group| {
            let Some(entry) = group.first() else {
                return false;
            };
            entry.series.to_lowercase().contains(&lowered) && entry.project_status.contains(status)
        });
        if ascending {
            sorted.reverse();
        }
        Ok(MangasPage {
            mangas: sorted
                .iter()
                .filter_map(|group| group.first().map(EntryDto::to_smanga))
                .collect(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let groups = self.chapters_data().await?;
        let name = manga
            .url
            .split_once("?n=")
            .map_or(manga.url.as_str(), |(_, name)| name);
        let group = Self::find_group(&groups, name)?;
        Ok(MangaUpdate {
            manga: group
                .first()
                .ok_or_else(|| SourceError::Other("invalid group index".to_owned()))?
                .to_smanga(),
            chapters: group.iter().map(EntryDto::to_schapter).collect(),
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
        self.fetch_page_list(chapter).await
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
        let url = self.image_url(page).await?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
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

fn status_value(filters: &[FilterChange]) -> Option<&'static str> {
    let state = filters
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    STATUSES.get(state).map(|(_, value)| *value)
}

fn sort_selection(filters: &[FilterChange]) -> (usize, bool) {
    filters
        .iter()
        .find(|change| change.position == 1)
        .and_then(|change| change.sort_state.as_ref())
        .map_or((0, false), |sort| {
            (usize::try_from(sort.index).unwrap_or(0), sort.ascending)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(series: &str, num: i32, status: &str) -> EntryDto {
        EntryDto {
            series: series.to_owned(),
            timestamp: "100".to_owned(),
            num,
            chapter_name: format!("Chapter {num}"),
            album_id: String::new(),
            project_name: series.to_lowercase().replace(' ', "-"),
            project_desc: String::new(),
            alt_name: String::new(),
            project_author: String::new(),
            project_artist: String::new(),
            project_thumb: String::new(),
            project_status: status.to_owned(),
            project_tags: String::new(),
        }
    }

    #[test]
    fn groups_keep_their_first_seen_order_and_sort_by_number() {
        let groups = group_entries(vec![
            entry("B", 1, "current"),
            entry("A", 1, "current"),
            entry("B", 3, "current"),
            entry("B", 2, "current"),
        ]);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups.first().unwrap().first().unwrap().series, "B");
        assert_eq!(
            groups
                .first()
                .unwrap()
                .iter()
                .map(|entry| entry.num)
                .collect::<Vec<_>>(),
            vec![3, 2, 1]
        );
    }

    #[test]
    fn albums_decrypt_with_the_site_key() {
        assert_eq!(
            decrypt_album("9CuH+dGnx3YI10A8gHlpyQ==").unwrap(),
            "iJgXSwu"
        );
    }

    #[test]
    fn chapters_convert_their_timestamps_to_milliseconds() {
        let mut chapter = entry("A", 38, "dropped");
        chapter.timestamp = "1684857943".to_owned();
        let converted = chapter.to_schapter();
        assert_eq!(converted.url, "/read?series=a&num=38");
        assert_eq!(converted.date_upload, 1_684_857_943_000);
        chapter.timestamp = String::new();
        assert_eq!(chapter.to_schapter().date_upload, 0);
    }

    #[test]
    fn statuses_match_the_project_field() {
        assert_eq!(parse_status("current"), 1);
        assert_eq!(parse_status("complete"), 2);
        assert_eq!(parse_status("dropped"), 5);
        assert_eq!(parse_status("licensed"), 3);
        assert_eq!(parse_status(""), 0);
    }
}
