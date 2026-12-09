use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
pub struct ConvexResponse {
    pub status: String,
    pub value: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FanficListDto {
    pub fanfics: Vec<FanficCardDto>,
    pub has_more: bool,
    pub next_start_index_key: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FanficCardDto {
    pub fanfic_slug: String,
    pub name: String,
    pub medium: String,
    pub updated_at: Option<f64>,
    pub description: Option<String>,
    pub what_if: Option<String>,
    #[serde(default)]
    pub contains_ai: bool,
    #[serde(default)]
    pub creator_credits: Vec<CreatorDto>,
    #[serde(default)]
    pub fandoms: Vec<NameDto>,
}

#[derive(Deserialize)]
pub struct SearchResultsDto {
    pub fanfics: Vec<SearchResultDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResultDto {
    pub fanfic_slug: String,
    pub name: String,
    pub medium: String,
    pub version: Option<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FanficPageDto {
    pub fanfic: FanficDto,
    pub episodes: Vec<EpisodeDto>,
    pub followers: Option<i32>,
}

impl FanficPageDto {
    pub fn comic_episodes(&self) -> &[EpisodeDto] {
        if self.fanfic.medium == "FANCOMIC" {
            &self.episodes
        } else {
            &[]
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FanficDto {
    pub fanfic_slug: String,
    pub name: String,
    pub medium: String,
    pub description: Option<String>,
    pub what_if: Option<String>,
    pub adapted_from: Option<String>,
    pub status: Option<String>,
    pub updated_at: Option<f64>,
    #[serde(default)]
    pub contains_ai: bool,
    #[serde(default)]
    pub creator_credits: Vec<CreatorDto>,
    #[serde(default)]
    pub fandoms: Vec<NameDto>,
    #[serde(default)]
    pub tags: Vec<NameDto>,
}

#[derive(Deserialize)]
pub struct CreatorDto {
    pub nickname: String,
    #[serde(default)]
    pub roles: Vec<String>,
}

#[derive(Deserialize)]
pub struct NameDto {
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeDto {
    pub name: String,
    pub number: i32,
    pub title: Option<String>,
    pub last_released_at: Option<f64>,
    pub views: Option<f64>,
    pub fancomic: Option<FancomicDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FancomicDto {
    pub page_count: i32,
    #[serde(default)]
    pub pages: Vec<PageDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageDto {
    pub updated_at: Option<f64>,
}
