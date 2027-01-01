use ext_common::api::{SChapter, SManga};
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct PageInfo {
    #[serde(rename = "hasNextPage")]
    pub has_next_page: bool,
    #[serde(default, rename = "endCursor")]
    pub end_cursor: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct HomeDto {
    pub ranking: RankingDto,
}

#[derive(Deserialize)]
pub(crate) struct RankingDto {
    #[serde(rename = "totalRanking")]
    pub total_ranking: Vec<MangaItemDto>,
}

#[derive(Deserialize)]
pub(crate) struct MangaItemDto {
    alias: String,
    title: String,
    #[serde(default, rename = "todaysJacketImageURL")]
    todays_jacket: Option<String>,
    #[serde(default, rename = "rectangleWithLogoImageURL")]
    rectangle: Option<String>,
}

impl MangaItemDto {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.alias.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self
                .todays_jacket
                .clone()
                .or_else(|| self.rectangle.clone()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct LatestResponse {
    #[serde(rename = "serialPerDayOfWeek")]
    pub serial_per_day_of_week: SerialPanel,
}

#[derive(Deserialize)]
pub(crate) struct SerialPanel {
    pub panels: SerialConnection,
}

#[derive(Deserialize)]
pub(crate) struct SerialConnection {
    pub edges: Vec<SerialEdge>,
    #[serde(rename = "pageInfo")]
    pub page_info: PageInfo,
}

#[derive(Deserialize)]
pub(crate) struct SerialEdge {
    pub node: SerialNode,
}

#[derive(Deserialize)]
pub(crate) struct SerialNode {
    #[serde(rename = "storyInfo")]
    pub story_info: StoryInfoRef,
}

#[derive(Deserialize)]
pub(crate) struct StoryInfoRef {
    pub magazine: MangaItemDto,
}

#[derive(Deserialize)]
pub(crate) struct FinishedResponseDto {
    #[serde(rename = "magazinesByCategory")]
    pub magazines_by_category: FinishedCategoryDto,
}

#[derive(Deserialize)]
pub(crate) struct FinishedCategoryDto {
    pub magazines: SearchConnection,
}

#[derive(Deserialize)]
pub(crate) struct SearchResponse {
    #[serde(rename = "searchComic")]
    pub search_comic: SearchConnection,
}

#[derive(Deserialize)]
pub(crate) struct SearchConnection {
    pub edges: Vec<SearchEdge>,
    #[serde(rename = "pageInfo")]
    pub page_info: PageInfo,
}

#[derive(Deserialize)]
pub(crate) struct SearchEdge {
    pub node: MangaItemDto,
}

#[derive(Deserialize)]
pub(crate) struct DetailsResponse {
    pub magazine: Details,
}

#[derive(Deserialize)]
pub(crate) struct Details {
    title: String,
    #[serde(default, rename = "authorName")]
    author_name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default, rename = "isFinished")]
    is_finished: Option<bool>,
    #[serde(default, rename = "squareWithLogoImageURL")]
    square: Option<String>,
    #[serde(default, rename = "rectangleWithLogoImageURL")]
    rectangle: Option<String>,
    #[serde(default, rename = "magazineTags")]
    magazine_tags: Option<Vec<Tag>>,
}

impl Details {
    #[must_use]
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            title: Some(self.title.clone()),
            author: self.author_name.clone(),
            description: self.description.clone(),
            genre: self.magazine_tags.as_ref().map(|tags| {
                tags.iter()
                    .map(|tag| tag.name.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            }),
            status: if self.is_finished == Some(true) { 2 } else { 1 },
            thumbnail_url: self.square.clone().or_else(|| self.rectangle.clone()),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Tag {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterResponse {
    pub magazine: ChapterInfos,
}

#[derive(Deserialize)]
pub(crate) struct ChapterInfos {
    #[serde(rename = "storyInfos")]
    pub story_infos: ChapterEdge,
}

#[derive(Deserialize)]
pub(crate) struct ChapterEdge {
    pub edges: Vec<StoryInfoEdge>,
}

#[derive(Deserialize)]
pub(crate) struct StoryInfoEdge {
    pub node: Chapters,
}

#[derive(Deserialize)]
pub(crate) struct Chapters {
    #[serde(rename = "storyId")]
    story_id: String,
    title: String,
    #[serde(default)]
    subtitle: Option<String>,
    #[serde(rename = "contentsRelease")]
    contents_release: i64,
    #[serde(default, rename = "isPurchased")]
    is_purchased: Option<bool>,
    #[serde(default, rename = "contentsAccessCondition")]
    contents_access_condition: Option<ContentsAccessCondition>,
    #[serde(rename = "storyContents")]
    story_contents: StoryContents,
}

impl Chapters {
    #[must_use]
    pub(crate) fn is_locked(&self) -> bool {
        if self.is_purchased != Some(false) {
            return false;
        }
        let free = self
            .contents_access_condition
            .as_ref()
            .map(|condition| condition.typename.as_str());
        if free != Some("FreeStoryContentsAccessCondition") {
            return true;
        }
        self.contents_access_condition
            .as_ref()
            .and_then(|condition| condition.info.as_ref())
            .and_then(|info| info.coins)
            .is_some_and(|coins| coins != 0)
    }

    #[must_use]
    pub(crate) fn to_schapter(&self, alias: &str) -> SChapter {
        let lock = if self.is_locked() { "🪙 " } else { "" };
        let name = match &self.subtitle {
            Some(subtitle) if !subtitle.is_empty() => format!("{} {subtitle}", self.title),
            _ => self.title.clone(),
        };
        let mut memo = serde_json::Map::new();
        memo.insert(
            "alias".to_owned(),
            serde_json::Value::String(alias.to_owned()),
        );
        memo.insert(
            "desktop".to_owned(),
            serde_json::Value::Bool(self.story_contents.typename == "StoryContents"),
        );
        SChapter {
            url: self.story_id.clone(),
            name: format!("{lock}{name}"),
            date_upload: self.contents_release,
            memo,
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct StoryContents {
    #[serde(rename = "__typename")]
    pub typename: String,
}

#[derive(Deserialize)]
pub(crate) struct ContentsAccessCondition {
    #[serde(rename = "__typename")]
    pub typename: String,
    #[serde(default)]
    pub info: Option<PurchaseInfo>,
}

#[derive(Deserialize)]
pub(crate) struct PurchaseInfo {
    #[serde(default)]
    pub coins: Option<i32>,
}

#[derive(Deserialize)]
pub(crate) struct ViewerResponse {
    pub magazine: ViewerContent,
}

#[derive(Deserialize)]
pub(crate) struct ViewerContent {
    #[serde(rename = "storyContents")]
    pub story_contents: ViewerInfo,
}

#[derive(Deserialize)]
pub(crate) struct ViewerInfo {
    #[serde(default, rename = "pageImages")]
    pub page_images: Option<ViewerImages>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub afterword: Option<Afterword>,
}

#[derive(Deserialize)]
pub(crate) struct ViewerImages {
    #[serde(rename = "pageCount")]
    pub count: i32,
    #[serde(rename = "pageImageBaseURL")]
    pub base_url: String,
    #[serde(rename = "pageImageSign")]
    pub sign: String,
}

#[derive(Deserialize)]
pub(crate) struct Afterword {
    #[serde(default, rename = "imageURL")]
    pub image_url: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct GraphQLError {
    pub message: String,
}

#[derive(Deserialize)]
pub(crate) struct GraphQLEnvelope<T> {
    pub data: Option<T>,
    pub errors: Option<Vec<GraphQLError>>,
}
