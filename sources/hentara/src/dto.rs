use ext_common::api::SManga;
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct HentaraIndexDto {
    #[serde(default)]
    pub comics: Vec<HentaraComicDto>,
}

#[derive(Deserialize)]
pub(crate) struct HentaraComicDto {
    pub title: String,
    pub slug: String,
    #[serde(default)]
    pub thumbnail_url: Option<String>,
    #[serde(default)]
    pub view_count: i32,
    #[serde(default)]
    pub latest_episode_date: Option<String>,
    #[serde(default)]
    pub genres: Vec<HentaraGenreDto>,
}

impl HentaraComicDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/manhwa/{}", self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: self.thumbnail_url.clone(),
            genre: Some(join_genres(&self.genres)),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct HentaraGenreDto {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct HentaraMangaDto {
    pub comic: HentaraComicFullDto,
    #[serde(default)]
    pub episodes: Vec<HentaraEpisodeShortDto>,
}

#[derive(Deserialize)]
pub(crate) struct HentaraComicFullDto {
    pub title: String,
    pub slug: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub thumbnail_url: Option<String>,
    #[serde(default)]
    pub genres: Vec<HentaraGenreDto>,
}

impl HentaraComicFullDto {
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/manhwa/{}", self.slug),
            title: Some(self.title.clone()),
            thumbnail_url: self.thumbnail_url.clone(),
            description: self.description.clone(),
            genre: Some(join_genres(&self.genres)),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct HentaraEpisodeShortDto {
    pub episode_number: i32,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
}

impl HentaraEpisodeShortDto {
    pub(crate) fn chapter_name(&self) -> String {
        let mut name = format!("Chapter {}", self.episode_number);
        if let Some(title) = self.title.as_deref()
            && !title.trim().is_empty()
        {
            name.push_str(" - ");
            name.push_str(title);
        }
        name
    }
}

#[derive(Deserialize)]
pub(crate) struct HentaraEpisodeDto {
    #[serde(default)]
    pub pages: Vec<HentaraPageDto>,
}

#[derive(Deserialize)]
pub(crate) struct HentaraPageDto {
    pub page_number: i32,
    pub image_url: String,
}

fn join_genres(genres: &[HentaraGenreDto]) -> String {
    genres
        .iter()
        .map(|genre| genre.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_name_appends_a_non_blank_title() {
        let chapter = HentaraEpisodeShortDto {
            episode_number: 20,
            title: Some("The End".to_owned()),
            created_at: None,
        };
        assert_eq!(chapter.chapter_name(), "Chapter 20 - The End");
    }

    #[test]
    fn chapter_name_skips_blank_titles() {
        for title in [None, Some(String::new()), Some("   ".to_owned())] {
            let chapter = HentaraEpisodeShortDto {
                episode_number: 7,
                title,
                created_at: None,
            };
            assert_eq!(chapter.chapter_name(), "Chapter 7");
        }
    }

    #[test]
    fn genres_join_with_comma_space() {
        let genres = vec![
            HentaraGenreDto {
                name: "Cheating".to_owned(),
            },
            HentaraGenreDto {
                name: "Drama".to_owned(),
            },
        ];
        assert_eq!(join_genres(&genres), "Cheating, Drama");
        assert_eq!(join_genres(&[]), "");
    }

    #[test]
    fn comic_url_is_built_from_the_slug() {
        let comic = HentaraComicDto {
            title: "Title".to_owned(),
            slug: "some-slug".to_owned(),
            thumbnail_url: None,
            view_count: 0,
            latest_episode_date: None,
            genres: Vec::new(),
        };
        assert_eq!(comic.to_smanga().url, "/manhwa/some-slug");
    }
}
