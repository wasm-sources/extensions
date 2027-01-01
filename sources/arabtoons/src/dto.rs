use super::BASE;
use ext_common::api::{SChapter, SManga};
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct Data<T> {
    pub data: T,
}
#[derive(Deserialize)]
pub(crate) struct Items<T> {
    pub items: Vec<T>,
}
#[derive(Deserialize)]
pub(crate) struct Browse {
    pub items: Vec<Card>,
    pub pagination: Pagination,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Pagination {
    pub has_next_page: bool,
}

fn cover(file: &str) -> String {
    format!("{BASE}/storage/covers/lg/{file}")
}

#[derive(Deserialize)]
pub(crate) struct Card {
    id: Option<i32>,
    slug: String,
    title: String,
    cover: Option<String>,
}
impl Card {
    pub(crate) fn manga(self) -> SManga {
        let mut manga = SManga {
            url: self.slug,
            title: Some(self.title),
            thumbnail_url: self.cover.as_deref().map(cover),
            ..Default::default()
        };
        if let Some(id) = self.id {
            manga.memo.insert("mangaId".into(), id.into());
        }
        manga
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Details {
    pub manga_details: Metadata,
    pub recommendations: Vec<Card>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Metadata {
    pub id: i32,
    title: String,
    cover: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    description: Option<String>,
    alternative_title: Option<String>,
    genres: Vec<Named>,
    status: Option<i32>,
}
impl Metadata {
    pub(crate) fn apply(self, m: &mut SManga) {
        m.memo.insert("mangaId".into(), self.id.into());
        m.title = Some(self.title);
        m.thumbnail_url = self.cover.as_deref().map(cover);
        m.author = self.author;
        m.artist = self.artist;
        m.alt_titles = self.alternative_title.clone().into_iter().collect();
        let description = self
            .description
            .into_iter()
            .chain(
                self.alternative_title
                    .map(|s| format!("Alternative Names: {s}")),
            )
            .collect::<Vec<_>>()
            .join("\n\n");
        m.description = (!description.is_empty()).then_some(description);
        m.genre = Some(
            self.genres
                .into_iter()
                .map(|g| g.name)
                .collect::<Vec<_>>()
                .join(", "),
        );
        m.status = match self.status {
            Some(1) => 1,
            Some(2) => 2,
            Some(3) => 5,
            Some(4) => 6,
            _ => 0,
        };
        m.initialized = true;
    }
}
#[derive(Deserialize)]
pub(crate) struct Chapter {
    slug: String,
    number: f32,
    title: Option<String>,
    date: Option<String>,
}
impl Chapter {
    pub(crate) fn chapter(self, slug: &str) -> SChapter {
        let mut name = format!("الفصل {}", self.number);
        if let Some(title) = self.title {
            name.push_str(" - ");
            name.push_str(&title);
        }
        SChapter {
            url: format!("{slug}/{}", self.slug),
            name,
            number: Some(self.number.to_string()),
            chapter_number: self.number,
            date_upload: self
                .date
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(&s).ok())
                .map_or(0, |date| date.timestamp_millis()),
            ..Default::default()
        }
    }
}
#[derive(Deserialize)]
pub(crate) struct Named {
    pub name: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Pages {
    pub manga_dir: String,
    pub chapter_dir: String,
    pub images: Vec<Named>,
}
