use ext_common::api::{Page, SChapter, SManga};
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct ResultDto<T> {
    pub result: T,
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    slug: String,
    name: String,
    thumbnail_url: String,
    author: Option<String>,
    synopsis: Option<String>,
    status: String,
    genres: Option<String>,
}

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

impl MangaDto {
    pub(crate) fn into_smanga(self) -> SManga {
        let lower = self.status.to_lowercase();
        let status = if lower.contains("ongoing") {
            STATUS_ONGOING
        } else if lower.contains("finished") {
            STATUS_COMPLETED
        } else {
            STATUS_UNKNOWN
        };
        SManga {
            url: self.slug,
            title: Some(self.name),
            thumbnail_url: Some(self.thumbnail_url),
            author: self.author,
            description: self.synopsis,
            status,
            genre: self.genres,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterDto {
    id: String,
    title: String,
    number: f32,
    fansub: String,
    created: i64,
}

impl ChapterDto {
    pub(crate) fn into_schapter(self) -> SChapter {
        SChapter {
            url: self.id,
            name: self.title,
            chapter_number: self.number,
            scanlator: Some(self.fansub),
            date_upload: self.created,
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    url: String,
}

impl PageDto {
    pub(crate) fn into_page(self, index: i32) -> Page {
        Page {
            index,
            url: String::new(),
            image_url: Some(self.url),
            music_key: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manga_status_matches_case_insensitively() {
        let make = |status: &str| {
            MangaDto {
                slug: "s".to_owned(),
                name: "n".to_owned(),
                thumbnail_url: "https://example.com/a.jpg".to_owned(),
                author: None,
                synopsis: None,
                status: status.to_owned(),
                genres: None,
            }
            .into_smanga()
            .status
        };
        assert_eq!(make("Ongoing"), STATUS_ONGOING);
        assert_eq!(make("ONGOING series"), STATUS_ONGOING);
        assert_eq!(make("Finished"), STATUS_COMPLETED);
        assert_eq!(make("other"), STATUS_UNKNOWN);
    }

    #[test]
    fn chapter_and_page_dto_convert_fields() {
        let chapter = ChapterDto {
            id: "slug/42".to_owned(),
            title: "Cap 1".to_owned(),
            number: 1.5,
            fansub: "Team".to_owned(),
            created: 1_700_000_000_000,
        }
        .into_schapter();
        assert_eq!(chapter.url, "slug/42");
        assert_eq!(chapter.name, "Cap 1");
        assert_eq!(chapter.chapter_number.to_bits(), 1.5_f32.to_bits());
        assert_eq!(chapter.scanlator.as_deref(), Some("Team"));
        assert_eq!(chapter.date_upload, 1_700_000_000_000);

        let page = PageDto {
            url: "https://cdn.example.com/0.jpg".to_owned(),
        }
        .into_page(3);
        assert_eq!(page.index, 3);
        assert_eq!(page.url, "");
        assert_eq!(
            page.image_url.as_deref(),
            Some("https://cdn.example.com/0.jpg")
        );
    }
}
