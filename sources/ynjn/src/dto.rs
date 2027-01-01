use ext_common::api::{MangasPage, Page, SChapter, SManga, UpdateStrategy};
use serde::Deserialize;
use serde_json::{Map, Value};

#[derive(Deserialize)]
pub(crate) struct Envelope<T> {
    pub data: T,
}

#[derive(Deserialize)]
pub(crate) struct RankingData {
    pub ranking: Ranking,
}

#[derive(Deserialize)]
pub(crate) struct Ranking {
    pub titles: Vec<RankedTitle>,
}

#[derive(Deserialize)]
pub(crate) struct RankedTitle {
    pub title: Title,
}

#[derive(Deserialize)]
pub(crate) struct Listing {
    pub has_next: Option<bool>,
    pub titles: Vec<Title>,
    pub total_count: i32,
    pub info: Option<Feature>,
}

impl Listing {
    pub(crate) fn into_page(self, has_next_page: bool) -> MangasPage {
        MangasPage {
            mangas: self.titles.into_iter().map(Title::into_manga).collect(),
            has_next_page,
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Feature {
    pub id: i32,
}

#[derive(Deserialize)]
pub(crate) struct Title {
    id: i32,
    image_url: String,
    name: String,
}

impl Title {
    pub(crate) fn into_manga(self) -> SManga {
        manga(self.id, self.name, Some(self.image_url))
    }
}

fn manga(id: i32, name: String, thumbnail_url: Option<String>) -> SManga {
    SManga {
        url: id.to_string(),
        title: Some(name),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

#[derive(Deserialize)]
pub(crate) struct LabelData {
    pub labels: Vec<Label>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct Label {
    pub id: i32,
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct BookData {
    pub book: Option<Book>,
}

#[derive(Deserialize)]
pub(crate) struct Book {
    author: Option<Vec<String>>,
    image_url: Option<String>,
    name: String,
    summary: Option<String>,
    tags: Option<Vec<Tag>>,
    title_id: i32,
}

impl Book {
    pub(crate) fn into_details(self) -> SManga {
        SManga {
            author: self.author.map(|authors| authors.join(", ")),
            description: self.summary,
            genre: self.tags.map(|tags| {
                tags.into_iter()
                    .map(|tag| tag.value)
                    .collect::<Vec<_>>()
                    .join(", ")
            }),
            initialized: true,
            ..manga(self.title_id, self.name, self.image_url)
        }
    }
}

#[derive(Deserialize)]
struct Tag {
    value: String,
}

#[derive(Deserialize)]
pub(crate) struct EpisodeData {
    pub episodes: Vec<Episode>,
}

#[derive(Deserialize)]
pub(crate) struct Episode {
    id: i32,
    name: String,
    reading_condition: String,
}

impl Episode {
    pub(crate) fn is_locked(&self) -> bool {
        self.reading_condition != "EPISODE_READ_CONDITION_FREE"
    }

    pub(crate) fn into_chapter(self, title_id: &str) -> SChapter {
        let name = if self.is_locked() {
            format!("🔒 {}", self.name)
        } else {
            self.name
        };
        SChapter {
            url: self.id.to_string(),
            name,
            date_upload: 0,
            chapter_number: -1.0,
            scanlator: None,
            memo: Map::from_iter([("titleId".to_owned(), Value::String(title_id.to_owned()))]),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ViewerData {
    pages: Vec<ViewerPage>,
}

impl ViewerData {
    pub(crate) fn into_pages(self) -> Vec<Page> {
        self.pages
            .into_iter()
            .filter_map(|page| page.manga_page)
            .map(|page| Page {
                index: page.number,
                url: String::new(),
                image_url: Some(format!("{}#scramble", page.image_url)),
                music_key: None,
            })
            .collect()
    }
}

#[derive(Deserialize)]
struct ViewerPage {
    manga_page: Option<MangaPage>,
}

#[derive(Deserialize)]
struct MangaPage {
    #[serde(rename = "page_image_url")]
    image_url: String,
    #[serde(rename = "page_number")]
    number: i32,
}
