#[cfg(target_arch = "wasm32")]
mod wasm;

mod descramble;

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{NaiveDateTime, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use serde::Deserialize;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256, Sha512};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://ciao.shogakukan.co.jp";
const API_URL: &str = "https://api.ciao.shogakukan.co.jp";
const PAGE_LIMIT: i32 = 25;

const CATEGORY_OPTIONS: &[(&str, bool, &str)] = &[
    ("(ランキング) まんが総合", true, "1"),
    ("(ランキング) 急上昇", true, "2"),
    ("(ランキング) 読切", true, "3"),
    ("(ランキング) ラブ", true, "4"),
    ("(ランキング) ホラー・ミステリー", true, "5"),
    ("(ランキング) ファンタジー", true, "6"),
    ("(ランキング) ギャグ・エッセイ", true, "7"),
    ("ギャグ・エッセイ", false, "1"),
    ("ラブ", false, "2"),
    ("ホラー・ミステリー", false, "3"),
    ("家族", false, "4"),
    ("青春・学園", false, "5"),
    ("友情", false, "6"),
    ("ファンタジー", false, "7"),
    ("ドリーム・サクセス", false, "8"),
    ("異世界", false, "9"),
    ("新人コミック大賞", false, "11"),
];

pub struct CiaoPlus {
    info: SourceInfo,
    net: Net,
}

impl CiaoPlus {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 1_585_589_665_574_145_721,
                name: "Ciao Plus".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Ciao Plus ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn hashed_headers(params: &BTreeMap<String, String>) -> String {
        let mut joined = String::new();
        for (index, (key, value)) in params.iter().enumerate() {
            if index > 0 {
                joined.push(',');
            }
            joined.push_str(&sha256_hex(key.as_bytes()));
            joined.push('_');
            joined.push_str(&sha512_hex(value.as_bytes()));
        }
        sha512_hex(sha256_hex(joined.as_bytes()).as_bytes())
    }

    async fn hashed_get(&self, url: &Url) -> Result<Response, SourceError> {
        let params: BTreeMap<String, String> = url
            .query_pairs()
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect();
        let request =
            Request::get(url.as_str()).header("X-Bambi-Hash", Self::hashed_headers(&params));
        self.net.send(request).await?.success()
    }

    async fn hashed_get_json<T: for<'de> Deserialize<'de>>(
        &self,
        url: &Url,
    ) -> Result<T, SourceError> {
        let response = self.hashed_get(url).await?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn ranking(&self, ranking_id: &str, page: i32) -> Result<MangasPage, SourceError> {
        let offset = (page - 1) * PAGE_LIMIT;
        let mut url = parse_url(&format!("{API_URL}/ranking/all"))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("platform", "3");
            pairs.append_pair("ranking_id", ranking_id);
            pairs.append_pair("offset", &offset.to_string());
            pairs.append_pair("limit", "26");
            pairs.append_pair("is_top", "0");
        }
        let ranking: RankingApiResponse = self.hashed_get_json(&url).await?;
        let title_ids: Vec<String> = ranking
            .ranking_title_list
            .iter()
            .map(|title| format!("{:05}", title.id))
            .collect();
        if title_ids.is_empty() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let has_next_page = i32::try_from(title_ids.len()).unwrap_or(0) > PAGE_LIMIT;
        let selected: Vec<String> = title_ids
            .into_iter()
            .take(usize::try_from(PAGE_LIMIT).unwrap_or(25))
            .collect();
        let mut details_url = parse_url(&format!("{API_URL}/title/list"))?;
        {
            let mut pairs = details_url.query_pairs_mut();
            pairs.append_pair("platform", "3");
            pairs.append_pair("title_id_list", &selected.join(","));
        }
        let result: TitleListResponse = self.hashed_get_json(&details_url).await?;
        Ok(MangasPage {
            mangas: result
                .title_list
                .into_iter()
                .map(TitleDetail::into_manga)
                .collect(),
            has_next_page,
        })
    }
}

#[async_trait]
impl Source for CiaoPlus {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Filter by".to_owned(),
            values: CATEGORY_OPTIONS
                .iter()
                .map(|(label, _, _)| (*label).to_owned())
                .collect(),
            default: 0,
        }])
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
        self.ranking("1", page).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mut url = parse_url(&format!("{API_URL}/title/weekly"))?;
        url.query_pairs_mut().append_pair("platform", "3");
        let result: TitleListResponse = self.hashed_get_json(&url).await?;
        let mut titles = result.title_list;
        titles.sort_by(|left, right| right.episode_free_updated.cmp(&left.episode_free_updated));
        Ok(MangasPage {
            mangas: titles.into_iter().map(TitleDetail::into_manga).collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            let mut url = parse_url(&format!("{API_URL}/search/title"))?;
            {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("keyword", query);
                pairs.append_pair("limit", "99999");
                pairs.append_pair("platform", "3");
            }
            let result: TitleListResponse = self.hashed_get_json(&url).await?;
            return Ok(MangasPage {
                mangas: result
                    .title_list
                    .into_iter()
                    .map(TitleDetail::into_manga)
                    .collect(),
                has_next_page: false,
            });
        }
        let index = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .unwrap_or(0);
        let (_, is_ranking, id) = CATEGORY_OPTIONS
            .get(index)
            .copied()
            .unwrap_or(("", true, "1"));
        if is_ranking {
            return self.ranking(id, page).await;
        }
        let mut url = parse_url(&format!("{API_URL}/search/title"))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("platform", "3");
            pairs.append_pair("genre_id", id);
            pairs.append_pair("limit", "99999");
        }
        let result: TitleListResponse = self.hashed_get_json(&url).await?;
        Ok(MangasPage {
            mangas: result
                .title_list
                .into_iter()
                .map(TitleDetail::into_manga)
                .collect(),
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
        let title_id = manga.url.rsplit('/').next().unwrap_or("").to_owned();
        let mut title_url = parse_url(&format!("{API_URL}/title/list"))?;
        {
            let mut pairs = title_url.query_pairs_mut();
            pairs.append_pair("platform", "3");
            pairs.append_pair("title_id_list", &title_id);
        }
        let detail: DetailResponse = self.hashed_get_json(&title_url).await?;
        let title = detail
            .title_list
            .into_iter()
            .next()
            .ok_or(SourceError::NotFound)?;
        let details = if fetch_details {
            if title.genre_id_list.as_ref().is_none_or(Vec::is_empty) {
                title.to_manga(None)
            } else {
                let genre_ids = title.genre_id_list.clone().unwrap_or_default();
                let mut genre_url = parse_url(&format!("{API_URL}/genre/list"))?;
                {
                    let mut pairs = genre_url.query_pairs_mut();
                    pairs.append_pair("platform", "3");
                    let ids = genre_ids
                        .iter()
                        .map(i32::to_string)
                        .collect::<Vec<_>>()
                        .join(",");
                    pairs.append_pair("genre_id_list", &ids);
                }
                let genres: GenreListResponse = self.hashed_get_json(&genre_url).await?;
                let genres = genres.genre_list.map(|list| {
                    list.iter()
                        .map(|genre| genre.genre_name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                });
                title.to_manga(genres.as_deref())
            }
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            if title.episode_id_list.as_ref().is_none_or(Vec::is_empty) {
                Vec::new()
            } else {
                let episode_ids = title.episode_id_list.clone().unwrap_or_default();
                let ids = episode_ids
                    .iter()
                    .map(i32::to_string)
                    .collect::<Vec<_>>()
                    .join(",");
                let params = BTreeMap::from([
                    ("platform".to_owned(), "3".to_owned()),
                    ("episode_id_list".to_owned(), ids.clone()),
                ]);
                let body: String = url::form_urlencoded::Serializer::new(String::new())
                    .extend_pairs([("platform", "3"), ("episode_id_list", ids.as_str())])
                    .finish();
                let request = Request::post(format!("{API_URL}/episode/list"), body.into_bytes())
                    .header("Content-Type", "application/x-www-form-urlencoded")
                    .header("X-Bambi-Hash", Self::hashed_headers(&params));
                let response = self.net.send(request).await?.success()?;
                let episodes: EpisodeListResponse = serde_json::from_slice(&response.body)
                    .map_err(|error| SourceError::Other(format!("json: {error}")))?;
                let mut chapters: Vec<SChapter> = episodes
                    .episode_list
                    .iter()
                    .map(|episode| episode.to_schapter(&title.title_name))
                    .collect();
                chapters.reverse();
                chapters
            }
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
        let manga_url = manga.map(|manga| {
            format!(
                "{BASE_URL}/comics/title/{}",
                manga.url.rsplit('/').next().unwrap_or("")
            )
        });
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                chapter
                    .memo
                    .get("titleId")
                    .and_then(Value::as_str)
                    .map(|title_id| {
                        format!("{BASE_URL}/comics/title/{title_id}/episode/{}", chapter.url)
                    })
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let mut url = parse_url(&format!("{API_URL}/web/episode/viewer"))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("platform", "3");
            pairs.append_pair("episode_id", &chapter.url);
        }
        let result: ViewerApiResponse = self.hashed_get_json(&url).await?;
        let fragment = if result.scramble_ver == Some(2) {
            "scramble_seed_v2"
        } else {
            "scramble_seed"
        };
        Ok(result
            .page_list
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{image_url}#{fragment}={}", result.scramble_seed)),
                music_key: None,
            })
            .collect())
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
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let (clean, seed, version) = descramble::split_fragment(&url);
        let fetched = match (seed, version) {
            (Some(seed), Some(version)) => {
                let response = self.net.send(Request::get(&clean)).await?.success()?;
                Fetched {
                    content_type: "image/jpeg".to_owned(),
                    body: descramble::descramble(&response.body, seed, version)?,
                }
            }
            _ => self.fetch_to_file(&clean).await?,
        };
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[derive(Deserialize)]
struct RankingApiResponse {
    ranking_title_list: Vec<RankingTitleId>,
}

#[derive(Deserialize)]
struct RankingTitleId {
    id: i32,
}

#[derive(Deserialize)]
struct TitleListResponse {
    title_list: Vec<TitleDetail>,
}

#[derive(Deserialize)]
struct TitleDetail {
    title_id: i32,
    title_name: String,
    thumbnail_image_url: Option<String>,
    episode_free_updated: Option<String>,
}

impl TitleDetail {
    fn into_manga(self) -> SManga {
        SManga {
            url: format!("{:05}", self.title_id),
            title: Some(self.title_name),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            thumbnail_url: self.thumbnail_image_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct DetailResponse {
    title_list: Vec<WebTitle>,
}

#[derive(Deserialize)]
struct WebTitle {
    title_id: i32,
    title_name: String,
    author_text: Option<String>,
    introduction_text: Option<String>,
    genre_id_list: Option<Vec<i32>>,
    episode_id_list: Option<Vec<i32>>,
    new_episode_update_cycle_text: Option<String>,
    thumbnail_image_url: Option<String>,
}

impl WebTitle {
    fn to_manga(&self, genres: Option<&str>) -> SManga {
        let mut description = String::new();
        if let Some(introduction) = &self.introduction_text {
            description.push_str(introduction);
        }
        if let Some(cycle) = &self.new_episode_update_cycle_text {
            description.push_str("\n\n");
            description.push_str(cycle);
        }
        SManga {
            url: format!("{:05}", self.title_id),
            title: Some(self.title_name.clone()),
            artist: None,
            author: self.author_text.clone(),
            description: (!description.is_empty()).then_some(description),
            genre: genres.map(str::to_owned),
            status: 0,
            thumbnail_url: self.thumbnail_image_url.clone(),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct GenreListResponse {
    genre_list: Option<Vec<GenreDetail>>,
}

#[derive(Deserialize)]
struct GenreDetail {
    genre_name: String,
}

#[derive(Deserialize)]
struct EpisodeListResponse {
    episode_list: Vec<Episode>,
}

#[derive(Deserialize)]
struct Episode {
    #[serde(rename = "episode_id")]
    id: i32,
    #[serde(rename = "episode_name")]
    name: String,
    index: Option<i32>,
    start_time: Option<String>,
    title_id: i32,
}

impl Episode {
    fn to_schapter(&self, manga_title: &str) -> SChapter {
        let original = self.name.trim();
        let name = if original.starts_with(manga_title.trim()) {
            match self.index {
                Some(index) => format!("【第{index}話】 {original}"),
                None => original.to_owned(),
            }
        } else {
            original.to_owned()
        };
        let mut memo = Map::new();
        memo.insert(
            "titleId".to_owned(),
            Value::String(format!("{:05}", self.title_id)),
        );
        SChapter {
            url: self.id.to_string(),
            name,
            chapter_number: self.index.map_or(-1.0, |index| {
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_precision_loss,
                    reason = "chapter numbers are small enough for f32"
                )]
                {
                    index as f32
                }
            }),
            scanlator: None,
            date_upload: parse_date(self.start_time.as_deref()),
            memo,
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct ViewerApiResponse {
    page_list: Vec<String>,
    scramble_seed: i64,
    scramble_ver: Option<i32>,
}

fn parse_url(raw: &str) -> Result<Url, SourceError> {
    Url::parse(raw).map_err(|error| SourceError::Other(error.to_string()))
}

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    let Ok(naive) = NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S") else {
        return 0;
    };
    let Some(zone) = chrono::FixedOffset::east_opt(9 * 3600) else {
        return 0;
    };
    zone.from_local_datetime(&naive)
        .single()
        .map_or(0, |date| date.timestamp_millis())
}

fn sha256_hex(data: &[u8]) -> String {
    to_hex(&Sha256::digest(data))
}

fn sha512_hex(data: &[u8]) -> String {
    to_hex(&Sha512::digest(data))
}

fn to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;

    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _formatted = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_match_the_documented_scheme() {
        assert_eq!(
            sha256_hex(b"platform"),
            "d294fcce0cc88587843099d85dd805aeef1b09a63b0db1dd3e4dc62a343c1db5"
        );
        assert_eq!(
            sha512_hex(b"3"),
            "3bafbf08882a2d10133093a1b8433f50563b93c14acd05b79028eb1d12799027241450980651994501423a66c276ae26c43b739bc65c4e16b10c3af6c202aebb"
        );
    }

    #[test]
    fn chapter_names_gain_an_index_when_they_start_with_the_title() {
        let episode = Episode {
            id: 1,
            name: "タイトル 第1話".to_owned(),
            index: Some(1),
            start_time: None,
            title_id: 577,
        };
        assert_eq!(
            episode.to_schapter("タイトル").name,
            "【第1話】 タイトル 第1話"
        );
    }

    #[test]
    fn dates_are_read_in_tokyo_time() {
        assert_eq!(parse_date(Some("2026-12-19 00:00:00")), 1_797_606_000_000);
        assert_eq!(parse_date(Some("nope")), 0);
    }
}
