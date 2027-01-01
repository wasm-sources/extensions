#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://ariatoon.com";
const API_URL: &str = "https://api.ariatoon.com/v1";
const CDN_URL: &str = "https://api.ariatoon.com/uploads";
const SOURCE_ID: i64 = 8_156_789_703_798_131_884;
const PAGE_LIMIT: usize = 20;
const GENRE_FILTER_POSITION: i32 = 2;
const FILTER_HINT: &str = "ملاحظة: لا يمكن استخدام البحث النصي مع الفلاتر";
const UNKNOWN_STATUS: i32 = 0;
const ONGOING_STATUS: i32 = 1;
const COMPLETED_STATUS: i32 = 2;
const ON_HIATUS_STATUS: i32 = 6;

const GENRES: &[(&str, &str)] = &[
    ("الكل", ""),
    ("تجسيد", "a8dbb6c9-93bb-46f3-a4ea-d8ffcf126096"),
    ("اعادة إحياء", "c4a7ed08-d9a3-4e95-8b58-e6fc67e56004"),
    ("فن معجبين", "87fda931-9ffe-496a-8ce2-df163524834f"),
    ("رياضي", "1e693af2-33da-4a9d-abc2-b9f5b7ce1e9c"),
    ("قصة قصيرة", "7b2b3b97-4ec8-49d0-b0db-ac5518cb43d3"),
    ("نفسي", "2ba91d6e-a106-440c-be5b-0f2e46d5fffa"),
    ("مغامرة", "16faa1ee-a809-4acc-97a7-ae6f8cbe6137"),
    ("مصاص دماء", "28d84eba-de60-4748-ae04-42e9b5776d46"),
    ("قوة خارقة", "b4676795-e440-4d3a-ac51-475303a9d2b5"),
    (
        "فنون الدفاع عن النفس",
        "16481cd5-3ad7-4dda-9737-50c8f607b6a7",
    ),
    ("عنف", "8bdf8691-6873-4a26-8966-f69b6c218ba2"),
    ("طبي", "28820879-ee69-40fe-a338-7b604033aa47"),
    ("شوجو", "d5db894b-c01b-42ae-913d-2ad1197a95e8"),
    ("شرطة", "fd998a81-fbba-4a3f-8332-473eee861972"),
    ("سينين", "5aec5131-f069-43ab-8714-a65532a8f757"),
    ("سحر", "abd7edd1-a6a4-4285-b253-92e885ae7255"),
    ("زمكاني", "994afa00-00eb-49cd-a77e-851243134f19"),
    ("دموى", "b6b2f032-d9d0-4366-9b71-dce24466156b"),
    ("خيال", "c7a8a731-1ec3-4241-a4fa-6067389ac195"),
    ("حياة مدرسية", "59042779-6c1a-454d-8595-c9ae9f9356ac"),
    ("تاريخي", "485a4351-f66c-481b-9f25-dcd038723bff"),
    ("إنتقام", "b430ba29-00b2-40f1-a314-f0ad9042b9a0"),
    ("ألعاب", "2e810cf2-cb4d-4bf6-aa40-25df91712043"),
    ("شريحة من الحياة", "28d98105-419a-4f33-89ca-0f040b890caf"),
    ("غموض", "ad930486-f830-4953-8be0-d3a070955922"),
    ("خيال علمي", "30f8cbc6-788d-467d-9dc8-86d3c774c00e"),
    ("كوميديا", "819cb8f1-31d3-4ec9-a653-a06d0717df66"),
    ("رعب", "4db48a10-acf5-441e-a9c2-b7a59dfe0d4b"),
    ("إثارة", "ac9b5657-0ea2-46c3-a99e-a987fe356395"),
    ("أكشن", "38c19662-9798-4c60-8f24-5c8d5331fa57"),
    ("فانتازيا", "61dd5a30-258c-45b0-bca5-0e78786dfa2b"),
    ("دراما", "1ee85204-43fb-460c-8709-9399b4b81d61"),
    ("رومانسية", "d47a8924-f0fe-4ef4-b1a7-cd893df59f84"),
    ("شونين", "4d8b9e77-890c-46c3-96c0-861bf38e98be"),
];

#[derive(Deserialize)]
struct PaginatedResponse<T> {
    data: Option<Vec<T>>,
}

#[derive(Deserialize)]
struct ItemResponse<T> {
    data: T,
}

#[derive(Deserialize)]
struct MangaDto {
    id: String,
    title: String,
    #[serde(rename = "coverPath")]
    cover_path: String,
    author: Option<String>,
    summary: Option<String>,
    status: Option<String>,
    announce: Option<String>,
}

#[derive(Deserialize)]
struct ChapterDto {
    id: String,
    #[serde(rename = "mangaID")]
    manga_id: String,
    #[serde(rename = "createdAt")]
    created_at: String,
    title: Option<String>,
    number: Option<f32>,
}

#[derive(Deserialize)]
struct EpisodeDetailsDto {
    #[serde(default)]
    images: Vec<String>,
}

pub struct AriaToon {
    info: SourceInfo,
    net: Net,
}

impl AriaToon {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "AriaToon".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("AriaToon ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Request::get(url).header("Accept", "application/json"))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn get_page(&self, url: &str) -> Result<MangasPage, SourceError> {
        let dto: PaginatedResponse<MangaDto> = self.get_json(url).await?;
        let has_next_page = dto
            .data
            .as_ref()
            .is_some_and(|data| data.len() == PAGE_LIMIT);
        let mangas = dto
            .data
            .unwrap_or_default()
            .iter()
            .map(MangaDto::to_smanga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }
}

impl MangaDto {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: self.id.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(format!("{CDN_URL}/{}", self.cover_path)),
            artist: None,
            author: self.author.clone(),
            description: Some(self.description()),
            genre: None,
            status: match self.status.as_deref() {
                Some("ongoing") => ONGOING_STATUS,
                Some("completed") => COMPLETED_STATUS,
                Some("hiatus") => ON_HIATUS_STATUS,
                _ => UNKNOWN_STATUS,
            },
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        }
    }

    fn description(&self) -> String {
        let mut out = String::new();
        if let Some(summary) = self
            .summary
            .as_deref()
            .filter(|text| !text.trim().is_empty())
        {
            out.push_str(summary);
        }
        if let Some(announce) = self
            .announce
            .as_deref()
            .filter(|text| !text.trim().is_empty())
        {
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            out.push_str("إعلان:\n");
            out.push_str(announce);
        }
        out
    }
}

impl ChapterDto {
    fn to_schapter(&self) -> SChapter {
        SChapter {
            url: format!("{}/episodes/{}", self.manga_id, self.id),
            name: self.name(),
            chapter_number: self.number.unwrap_or(-1.0),
            scanlator: None,
            date_upload: parse_instant(&self.created_at),
            memo: Map::new(),
            ..Default::default()
        }
    }

    fn name(&self) -> String {
        let title = self.title.as_deref().filter(|text| !text.trim().is_empty());
        let mut out = String::new();
        if let Some(number) = self.number {
            out.push_str("الفصل ");
            out.push_str(kotlin_float(number).trim_end_matches(".0"));
            if title.is_some() {
                out.push_str(" - ");
            }
        }
        if let Some(title) = title {
            out.push_str(title);
        }
        if out.is_empty() {
            out.push_str("الفصل");
        }
        out
    }
}

fn kotlin_float(value: f32) -> String {
    if value.fract() == 0.0 {
        format!("{value:.1}")
    } else {
        value.to_string()
    }
}

fn parse_instant(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

fn genre_id(filters: &[FilterChange]) -> String {
    let state = filters
        .iter()
        .find(|change| change.position == GENRE_FILTER_POSITION)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    GENRES
        .get(state)
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

#[async_trait]
impl Source for AriaToon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "التصنيفات".to_owned(),
                values: GENRES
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
        self.get_page(&format!(
            "{API_URL}/feed/mangas/popular?page={page}&limit=20"
        ))
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_page(&format!("{API_URL}/mangas?page={page}&limit=20"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let genre = genre_id(filters);
        if !query.is_empty() {
            let mut url = Url::parse(&format!("{API_URL}/mangas/search"))
                .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
            url.query_pairs_mut()
                .append_pair("page", &page.to_string())
                .append_pair("limit", "20")
                .append_pair("search", query);
            if let Some(query) = url.query().map(|query| query.replace('+', "%20")) {
                url.set_query(Some(&query));
            }
            self.get_page(url.as_str()).await
        } else if !genre.is_empty() {
            self.get_page(&format!(
                "{API_URL}/mangas/filters/{genre}?page={page}&limit=20&language=ar"
            ))
            .await
        } else {
            self.get_page(&format!("{API_URL}/mangas?page={page}&limit=20"))
                .await
        }
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = if fetch_details {
            let dto: ItemResponse<MangaDto> = self
                .get_json(&format!("{API_URL}/mangas/{}", manga.url))
                .await?;
            dto.data.to_smanga()
        } else {
            manga.clone()
        };
        let chapters = if fetch_chapters {
            let dto: PaginatedResponse<ChapterDto> = self
                .get_json(&format!(
                    "{API_URL}/mangas/{}/episodes?direction=desc&publishStatus=published&limit=100&page=1",
                    manga.url
                ))
                .await?;
            dto.data
                .unwrap_or_default()
                .iter()
                .map(ChapterDto::to_schapter)
                .collect()
        } else {
            chapters
        };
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
        Ok((
            manga.map(|manga| format!("{BASE_URL}/series/manga/{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}/series/manga/{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let manga_id = chapter
            .url
            .split_once("/episodes/")
            .map_or(chapter.url.as_str(), |(manga, _)| manga);
        let episode_id = chapter
            .url
            .rsplit_once('/')
            .map_or(chapter.url.as_str(), |(_, id)| id);
        let dto: ItemResponse<EpisodeDetailsDto> = self
            .get_json(&format!(
                "{API_URL}/mangas/{manga_id}/episodes/{episode_id}"
            ))
            .await?;
        Ok(dto
            .data
            .images
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{CDN_URL}/{image}")),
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
        let fetched = self.fetch_thumbnail(&self.image_url(page).await?).await?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_chapter_numbers_like_kotlin_floats() {
        assert_eq!(kotlin_float(8.0), "8.0");
        assert_eq!(kotlin_float(8.5), "8.5");
        assert_eq!(kotlin_float(0.0), "0.0");
    }

    #[test]
    fn builds_chapter_names_like_the_original() {
        let dto = ChapterDto {
            id: "e1".to_owned(),
            manga_id: "m1".to_owned(),
            created_at: "2025-07-14T16:30:02.498699Z".to_owned(),
            title: Some("الفصل الثامن".to_owned()),
            number: Some(8.0),
        };
        let chapter = dto.to_schapter();
        assert_eq!(chapter.url, "m1/episodes/e1");
        assert_eq!(chapter.name, "الفصل 8 - الفصل الثامن");
        assert_eq!(chapter.chapter_number, 8.0);
        assert_eq!(chapter.date_upload, 1_752_510_602_498);

        let bare = ChapterDto {
            title: Some("مقدمة".to_owned()),
            number: None,
            ..dto
        };
        assert_eq!(bare.to_schapter().name, "مقدمة");
        assert_eq!(bare.to_schapter().chapter_number, -1.0);
    }

    #[test]
    fn parses_recorded_instants() {
        assert_eq!(
            parse_instant("2025-07-05T17:09:17.214737Z"),
            1_751_735_357_214
        );
        assert_eq!(parse_instant("not a date"), 0);
    }

    #[test]
    fn description_appends_the_announcement() {
        let dto = MangaDto {
            id: "id".to_owned(),
            title: "title".to_owned(),
            cover_path: "cover.png".to_owned(),
            author: None,
            summary: Some("summary".to_owned()),
            status: Some("ongoing".to_owned()),
            announce: Some("announce".to_owned()),
        };
        assert_eq!(dto.description(), "summary\n\nإعلان:\nannounce");
        assert_eq!(
            dto.to_smanga().thumbnail_url.as_deref(),
            Some("https://api.ariatoon.com/uploads/cover.png")
        );
        assert_eq!(dto.to_smanga().status, 1);
    }

    #[test]
    fn genre_filter_falls_back_to_no_genre() {
        assert_eq!(genre_id(&[]), "");
        assert_eq!(
            genre_id(&[FilterChange {
                position: 2,
                select_state: Some(4),
                ..FilterChange::default()
            }]),
            "1e693af2-33da-4a9d-abc2-b9f5b7ce1e9c"
        );
        assert_eq!(
            genre_id(&[FilterChange {
                position: 2,
                select_state: Some(0),
                ..FilterChange::default()
            }]),
            ""
        );
    }
}
