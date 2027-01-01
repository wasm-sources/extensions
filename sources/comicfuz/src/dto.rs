use ext_common::api::SourceError;

use crate::proto::{Field, fields};

pub(crate) struct Manga {
    pub id: i64,
    pub title: String,
    pub cover: String,
    pub description: String,
}

impl Manga {
    fn message(bytes: &[u8]) -> Result<Option<Self>, SourceError> {
        let mut manga = Self {
            id: 0,
            title: String::new(),
            cover: String::new(),
            description: String::new(),
        };
        let mut seen = false;
        for (field, value) in fields(bytes)? {
            seen = true;
            match field {
                1 => manga.id = value.int().unwrap_or(0),
                2 => manga.title = value.text().unwrap_or_default(),
                4 => manga.cover = value.text().unwrap_or_default(),
                14 => manga.description = value.text().unwrap_or_default(),
                _ => {}
            }
        }
        Ok(seen.then_some(manga))
    }
}

pub(crate) fn manga_list(bytes: &[u8]) -> Result<Vec<Manga>, SourceError> {
    let mut mangas = Vec::new();
    for (field, value) in fields(bytes)? {
        if field == 1
            && let Some(message) = value.message()
            && let Some(manga) = Manga::message(message)?
        {
            mangas.push(manga);
        }
    }
    Ok(mangas)
}

pub(crate) struct SearchResults {
    pub mangas: Vec<Manga>,
    pub page_count: i64,
}

pub(crate) fn search(bytes: &[u8]) -> Result<SearchResults, SourceError> {
    let mut mangas = Vec::new();
    let mut page_count = 0;
    for (field, value) in fields(bytes)? {
        match (field, &value) {
            (2, Field::Bytes(message)) => {
                if let Some(manga) = Manga::message(message)? {
                    mangas.push(manga);
                }
            }
            (6, Field::Varint(count)) => page_count = i64::try_from(*count).unwrap_or(0),
            _ => {}
        }
    }
    Ok(SearchResults { mangas, page_count })
}

pub(crate) struct Chapter {
    pub id: i64,
    pub title: String,
    pub date: String,
    pub points: i64,
}

pub(crate) struct MangaDetails {
    pub manga: Manga,
    pub chapters: Vec<Chapter>,
    pub authors: Vec<String>,
    pub tags: Vec<String>,
}

pub(crate) fn manga_details(bytes: &[u8]) -> Result<MangaDetails, SourceError> {
    let mut details = MangaDetails {
        manga: Manga {
            id: 0,
            title: String::new(),
            cover: String::new(),
            description: String::new(),
        },
        chapters: Vec::new(),
        authors: Vec::new(),
        tags: Vec::new(),
    };
    for (field, value) in fields(bytes)? {
        match (field, &value) {
            (2, Field::Bytes(message)) => {
                if let Some(manga) = Manga::message(message)? {
                    details.manga = manga;
                }
            }
            (3, _) => {
                if let Some(message) = value.message()
                    && let Some(chapters) = chapter_group(message)?
                {
                    details.chapters.extend(chapters);
                }
            }
            (4, _) => {
                if let Some(name) = value.message().and_then(author_name) {
                    details.authors.push(name);
                }
            }
            (7, _) => {
                if let Some(name) = value.message().and_then(nested_name) {
                    details.tags.push(name);
                }
            }
            _ => {}
        }
    }
    Ok(details)
}

fn chapter_group(bytes: &[u8]) -> Result<Option<Vec<Chapter>>, SourceError> {
    let mut chapters = Vec::new();
    let mut seen = false;
    for (field, value) in fields(bytes)? {
        seen = true;
        if field == 2
            && let Some(message) = value.message()
            && let Some(chapter) = chapter(message)?
        {
            chapters.push(chapter);
        }
    }
    Ok(seen.then_some(chapters))
}

fn chapter(bytes: &[u8]) -> Result<Option<Chapter>, SourceError> {
    let mut subtitle = String::new();
    let mut chapter = Chapter {
        id: 0,
        title: String::new(),
        date: String::new(),
        points: 0,
    };
    let mut seen = false;
    for (field, value) in fields(bytes)? {
        seen = true;
        match field {
            1 => chapter.id = value.int().unwrap_or(0),
            2 => chapter.title = value.text().unwrap_or_default(),
            3 => subtitle = value.text().unwrap_or_default(),
            5 => {
                if let Some(message) = value.message()
                    && let Some(amount) = point_amount(message)
                {
                    chapter.points = amount;
                }
            }
            8 => chapter.date = value.text().unwrap_or_default(),
            _ => {}
        }
    }
    if !subtitle.is_empty() {
        chapter.title.push(' ');
        chapter.title.push_str(&subtitle);
    }
    Ok(seen.then_some(chapter))
}

fn point_amount(bytes: &[u8]) -> Option<i64> {
    fields(bytes)
        .ok()?
        .into_iter()
        .find(|(field, _)| *field == 2)
        .and_then(|(_, value)| value.int())
}

fn author_name(bytes: &[u8]) -> Option<String> {
    for (field, value) in fields(bytes).ok()? {
        if field == 1
            && let Some(inner) = value.message()
            && let Some(name) = nested_name(inner)
        {
            return Some(name);
        }
    }
    nested_name(bytes)
}

fn nested_name(bytes: &[u8]) -> Option<String> {
    fields(bytes)
        .ok()?
        .into_iter()
        .find(|(field, _)| *field == 2)
        .and_then(|(_, value)| value.text())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{write_int, write_message, write_text};

    fn message(build: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
        let mut out = Vec::new();
        build(&mut out);
        out
    }

    fn manga(id: i64, title: &str) -> Vec<u8> {
        message(|out| {
            write_int(out, 1, id);
            write_text(out, 2, title);
            write_text(out, 4, "/c/x.webp");
            write_text(out, 14, "desc");
        })
    }

    #[test]
    fn list_entries_are_read_from_field_one() {
        let body = message(|out| {
            write_message(out, 1, &manga(4303, "阿修羅式"));
            write_message(out, 1, &manga(4219, "ウスい"));
        });
        let mangas = manga_list(&body).unwrap();
        assert_eq!(mangas.len(), 2);
        assert_eq!(mangas.first().unwrap().id, 4303);
        assert_eq!(mangas.first().unwrap().title, "阿修羅式");
        assert_eq!(mangas.get(1).unwrap().description, "desc");
    }

    #[test]
    fn search_reads_mangas_and_the_page_count() {
        let body = message(|out| {
            write_message(out, 2, &manga(1, "a"));
            write_int(out, 6, 9);
        });
        let results = search(&body).unwrap();
        assert_eq!(results.mangas.len(), 1);
        assert_eq!(results.page_count, 9);
        let empty = search(&message(|out| write_int(out, 6, 1))).unwrap();
        assert!(empty.mangas.is_empty());
        assert_eq!(empty.page_count, 1);
    }

    #[test]
    fn details_carry_groups_authors_and_tags() {
        let chapter = message(|out| {
            write_int(out, 1, 19852);
            write_text(out, 2, "１巻 第５話 （２）");
            write_message(
                out,
                5,
                &message(|points| {
                    write_int(points, 2, 60);
                }),
            );
            write_text(out, 8, "2019/12/15");
        });
        let group = message(|out| write_message(out, 2, &chapter));
        let author = message(|out| {
            write_message(
                out,
                1,
                &message(|name| {
                    write_int(name, 1, 489);
                    write_text(name, 2, "木下ネリ");
                }),
            );
        });
        let tag = message(|out| {
            write_int(out, 1, 6);
            write_text(out, 2, "土曜日");
        });
        let body = message(|out| {
            write_message(out, 2, &manga(1818, "タイトル"));
            write_message(out, 3, &group);
            write_message(out, 4, &author);
            write_message(out, 7, &tag);
        });
        let details = manga_details(&body).unwrap();
        assert_eq!(details.manga.title, "タイトル");
        assert_eq!(details.chapters.len(), 1);
        assert_eq!(details.chapters.first().unwrap().points, 60);
        assert_eq!(details.authors, vec!["木下ネリ".to_owned()]);
        assert_eq!(details.tags, vec!["土曜日".to_owned()]);
    }

    #[test]
    fn a_missing_message_is_not_a_manga() {
        assert!(manga_list(&[]).unwrap().is_empty());
        assert_eq!(details_or_default(&[]), 0);
    }

    fn details_or_default(bytes: &[u8]) -> i64 {
        manga_details(bytes).map_or(0, |details| details.manga.id)
    }
}

#[derive(Default)]
pub(crate) struct Image {
    pub url: String,
    pub iv: String,
    pub encryption_key: String,
    pub is_extra_page: bool,
}

pub(crate) struct ViewerPage {
    pub image: Option<Image>,
}

pub(crate) fn viewer_pages(bytes: &[u8]) -> Result<Vec<Image>, SourceError> {
    let response = fields(bytes)?;
    let data = response
        .iter()
        .find_map(|(field, value)| if *field == 2 { value.message() } else { None })
        .ok_or_else(|| SourceError::Other("Missing viewer data".into()))?;
    let mut pages = Vec::new();
    for (field, value) in fields(data)? {
        if field != 2 {
            continue;
        }
        let Some(message) = value.message() else {
            continue;
        };
        let mut page = ViewerPage { image: None };
        for (inner, inner_value) in fields(message)? {
            if inner == 1
                && let Some(image) = inner_value.message().and_then(image)
            {
                page.image = Some(image);
            }
        }
        if let Some(image) = page.image
            && !image.is_extra_page
        {
            pages.push(image);
        }
    }
    Ok(pages)
}

fn image(bytes: &[u8]) -> Option<Image> {
    let mut image = Image::default();
    let mut seen = false;
    for (field, value) in fields(bytes).ok()? {
        seen = true;
        match field {
            1 => image.url = value.text().unwrap_or_default(),
            3 => image.iv = value.text().unwrap_or_default(),
            4 => image.encryption_key = value.text().unwrap_or_default(),
            7 => image.is_extra_page = value.int().unwrap_or(0) != 0,
            _ => {}
        }
    }
    seen.then_some(image)
}

#[cfg(test)]
mod viewer_tests {
    use super::*;
    use crate::proto::{write_int, write_message, write_text};

    fn image_message(url: &str, extra: i64) -> Vec<u8> {
        let mut out = Vec::new();
        write_text(&mut out, 1, url);
        write_int(&mut out, 7, extra);
        out
    }

    #[test]
    fn pages_skip_extra_images_and_keep_the_urls() {
        let first = image_message("/a.webp", 0);
        let extra = image_message("/b.webp", 1);
        let mut body = Vec::new();
        for image in [&first, &extra] {
            let mut page = Vec::new();
            write_message(&mut page, 1, image);
            write_message(&mut body, 2, &page);
        }
        let mut response = Vec::new();
        write_message(&mut response, 2, &body);
        let pages = viewer_pages(&response).unwrap();
        assert_eq!(pages.len(), 1);
        assert_eq!(pages.first().unwrap().url, "/a.webp");
    }
}
