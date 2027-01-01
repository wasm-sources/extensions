use std::fmt::Write as _;

use ext_common::api::{SManga, SourceError, UpdateStrategy};
use serde::Deserialize;
use serde_json::Value;

use crate::markdown::MarkdownDescription;

pub(crate) const IMAGE_CDN: &str = "https://static.galleryepic.xyz/image";

#[derive(Deserialize)]
pub(crate) struct CosplayDto {
    #[serde(rename = "createdAt")]
    created_at: String,
    cover: String,
    images: Vec<String>,
    #[serde(rename = "charactersAndCosers")]
    characters_and_cosers: Vec<CharactersAndCosersDto>,
}

#[derive(Deserialize)]
struct CharactersAndCosersDto {
    coser: CoserDto,
    character: CharacterDto,
}

#[derive(Deserialize)]
struct CoserDto {
    name: String,
    #[serde(rename = "nameEnglish")]
    name_english: String,
}

impl CoserDto {
    fn coser_name(&self, lang: &str) -> &str {
        if lang == "zh" {
            &self.name
        } else {
            &self.name_english
        }
    }
}

#[derive(Deserialize)]
struct CharacterDto {
    character: String,
    #[serde(rename = "characterEnglish")]
    character_english: String,
    parody: Option<ParodyDto>,
}

impl CharacterDto {
    fn character_name(&self, lang: &str) -> &str {
        if lang == "zh" {
            &self.character
        } else {
            &self.character_english
        }
    }
}

#[derive(Deserialize)]
struct ParodyDto {
    parody: String,
    #[serde(rename = "parodyEnglish")]
    parody_english: String,
}

impl ParodyDto {
    fn parody_name(&self, lang: &str) -> &str {
        if lang == "zh" {
            &self.parody
        } else {
            &self.parody_english
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct AlbumDto {
    #[serde(rename = "createdAt")]
    created_at: String,
    cover: String,
    images: Vec<String>,
    title: String,
    #[serde(rename = "titleEnglish")]
    title_english: String,
    serie: Option<SerieDto>,
    models: Vec<AlbumModelDto>,
}

#[derive(Deserialize)]
struct AlbumModelDto {
    model: ModelDto,
}

#[derive(Deserialize)]
struct ModelDto {
    name: String,
    #[serde(rename = "nameEnglish")]
    name_english: String,
}

impl ModelDto {
    fn model_name(&self, lang: &str) -> &str {
        if lang == "zh" {
            &self.name
        } else {
            &self.name_english
        }
    }
}

#[derive(Deserialize)]
struct SerieDto {
    serie: String,
    #[serde(rename = "serieEnglish")]
    serie_english: String,
}

impl SerieDto {
    fn serie_name(&self, lang: &str) -> &str {
        if lang == "zh" {
            &self.serie
        } else {
            &self.serie_english
        }
    }
}

pub(crate) enum Gallery {
    Cosplay(CosplayDto),
    Album(AlbumDto),
}

impl Gallery {
    pub(crate) fn from_json(value: Value, cosplay: bool) -> Result<Self, SourceError> {
        if cosplay {
            serde_json::from_value(value)
                .map(Self::Cosplay)
                .map_err(|error| SourceError::Other(error.to_string()))
        } else {
            serde_json::from_value(value)
                .map(Self::Album)
                .map_err(|error| SourceError::Other(error.to_string()))
        }
    }

    pub(crate) fn created_at(&self) -> &str {
        match self {
            Self::Cosplay(dto) => &dto.created_at,
            Self::Album(dto) => &dto.created_at,
        }
    }

    pub(crate) fn images(&self) -> &[String] {
        match self {
            Self::Cosplay(dto) => &dto.images,
            Self::Album(dto) => &dto.images,
        }
    }

    pub(crate) fn to_manga(&self, mut manga: SManga, lang: &str) -> Result<SManga, SourceError> {
        match self {
            Self::Cosplay(dto) => {
                let link = dto
                    .characters_and_cosers
                    .first()
                    .ok_or_else(|| SourceError::Other("missing coser".to_owned()))?;
                let coser = link.coser.coser_name(lang);
                let character = link.character.character_name(lang);
                let parody = link
                    .character
                    .parody
                    .as_ref()
                    .map(|parody| parody.parody_name(lang));
                let mut title = format!("{coser} – {character} Cosplay");
                if let Some(parody) = parody {
                    let _formatted = write!(title, " ({parody})");
                }
                manga.title = Some(title);
                manga.author = Some(coser.to_owned());
                manga.extra_info = [
                    ("Cosplayer", Some(coser.to_owned())),
                    ("Character", Some(character.to_owned())),
                    ("Published", Some(published(&dto.created_at).to_owned())),
                ]
                .into_iter()
                .filter_map(|(label, value)| {
                    value
                        .filter(|s| !s.trim().is_empty())
                        .map(|value| ext_common::api::ExtraInfo {
                            label: label.to_owned(),
                            value,
                        })
                })
                .collect();
                manga.genre = join_not_null([parody, Some(character)]);
                manga.thumbnail_url = Some(cover(&dto.cover));
                manga.description = MarkdownDescription::default()
                    .field("Cosplayer", coser)
                    .field("Character", character)
                    .field("Published", published(&dto.created_at))
                    .build();
                manga.status = 2;
                manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
            }
            Self::Album(dto) => {
                let album_title = if lang == "zh" {
                    &dto.title
                } else {
                    &dto.title_english
                };
                let models: Vec<&str> = dto
                    .models
                    .iter()
                    .map(|model| model.model.model_name(lang))
                    .filter(|name| *name != "-")
                    .collect();
                let series = dto
                    .serie
                    .as_ref()
                    .map(|serie| serie.serie_name(lang))
                    .filter(|name| *name != "-");
                manga.title = Some(album_title.clone());
                manga.author = (!models.is_empty()).then(|| models.join(", "));
                manga.extra_info = [
                    ("Model", Some(models.join(", "))),
                    ("Series", series.map(str::to_owned)),
                    ("Published", Some(published(&dto.created_at).to_owned())),
                ]
                .into_iter()
                .filter_map(|(label, value)| {
                    value
                        .filter(|s| !s.trim().is_empty())
                        .map(|value| ext_common::api::ExtraInfo {
                            label: label.to_owned(),
                            value,
                        })
                })
                .collect();
                manga.genre = series.map(str::to_owned);
                manga.thumbnail_url = Some(cover(&dto.cover));
                manga.description = MarkdownDescription::default()
                    .fields("Model", &models)
                    .field("Series", series.unwrap_or_default())
                    .field("Published", published(&dto.created_at))
                    .build();
                manga.status = 2;
                manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
            }
        }
        manga.genres = manga
            .genre
            .as_deref()
            .unwrap_or_default()
            .split(", ")
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        Ok(manga)
    }
}

fn cover(value: &str) -> String {
    format!("{IMAGE_CDN}/{value}")
}

fn published(created_at: &str) -> &str {
    created_at
        .split_once('T')
        .map_or(created_at, |(date, _)| date)
}

fn join_not_null<const N: usize>(values: [Option<&str>; N]) -> Option<String> {
    let text = values.into_iter().flatten().collect::<Vec<_>>().join(", ");
    (!text.is_empty()).then_some(text)
}
