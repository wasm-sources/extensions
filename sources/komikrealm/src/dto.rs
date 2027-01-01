use ext_common::api::{SChapter, SManga, SourceError, UpdateStrategy};

use crate::date::instant_millis;
use crate::markdown::MarkdownDescription;
use crate::qwik::Json;

const OWN_PATHS: &[&str] = &["manhwa", "manhua", "doujinshi"];

fn invalid(context: &str) -> SourceError {
    SourceError::Other(format!("KomikRealm: {context}"))
}

fn optional_str(value: &Json, key: &str) -> Result<Option<String>, SourceError> {
    match value.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(invalid(&format!("{key} is not a string"))),
    }
}

fn required_str(value: &Json, key: &str) -> Result<String, SourceError> {
    optional_str(value, key)?.ok_or_else(|| invalid(&format!("missing {key}")))
}

fn list_field<'a>(value: &'a Json, key: &str) -> Result<&'a [Json], SourceError> {
    match value.get(key) {
        None => Ok(&[]),
        Some(Json::Array(items)) => Ok(items),
        Some(_) => Err(invalid(&format!("{key} is not a list"))),
    }
}

pub(crate) struct Series {
    title: String,
    slug: String,
    type_name: String,
    poster: Option<String>,
    synopsis: Option<String>,
    alter: Option<String>,
    status: Option<String>,
    chapters: Vec<Chapter>,
    taxonomies: Vec<Taxonomy>,
}

impl Series {
    pub(crate) fn parse_list(value: &Json) -> Result<Vec<Self>, SourceError> {
        value
            .as_array()
            .ok_or_else(|| invalid("series list is not an array"))?
            .iter()
            .map(Self::parse)
            .collect()
    }

    pub(crate) fn parse(value: &Json) -> Result<Self, SourceError> {
        if value.as_object().is_none() {
            return Err(invalid("series is not an object"));
        }
        Ok(Self {
            title: required_str(value, "title")?,
            slug: required_str(value, "slug")?,
            type_name: required_str(value, "type")?,
            poster: optional_str(value, "poster")?,
            synopsis: optional_str(value, "synopsis")?,
            alter: optional_str(value, "alter")?,
            status: optional_str(value, "status")?,
            chapters: list_field(value, "chapters")?
                .iter()
                .map(Chapter::parse)
                .collect::<Result<Vec<_>, _>>()?,
            taxonomies: list_field(value, "taxonomy_relation")?
                .iter()
                .map(Taxonomy::parse)
                .collect::<Result<Vec<_>, _>>()?,
        })
    }

    pub(crate) fn path(&self) -> String {
        let kind = self.type_name.to_lowercase();
        let kind = if OWN_PATHS.contains(&kind.as_str()) {
            kind
        } else {
            "manga".to_owned()
        };
        format!("/{kind}/{}/", self.slug)
    }

    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.path(),
            title: Some(self.title.clone()),
            thumbnail_url: self.poster.as_deref().map(image_url),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }

    pub(crate) fn to_details(&self) -> SManga {
        let mut manga = self.to_smanga();
        let mut groups: Vec<(String, Vec<String>)> = Vec::new();
        for taxonomy in &self.taxonomies {
            if taxonomy.name.to_lowercase() == "unknown" {
                continue;
            }
            match groups
                .iter_mut()
                .find(|(kind, _)| *kind == taxonomy.type_name)
            {
                Some((_, names)) => names.push(taxonomy.name.clone()),
                None => groups.push((taxonomy.type_name.clone(), vec![taxonomy.name.clone()])),
            }
        }
        let names_for = |kind: &str| {
            groups
                .iter()
                .find(|(name, _)| name == kind)
                .map(|(_, names)| distinct(names))
                .filter(|names| !names.is_empty())
        };
        let genre = std::iter::once(self.type_name.clone())
            .chain(names_for("genre").unwrap_or_default())
            .collect::<Vec<_>>()
            .join(", ");
        manga.author = names_for("author").map(|names| names.join(", "));
        manga.artist = names_for("artist").map(|names| names.join(", "));
        manga.genre = Some(genre);
        manga.genres = manga.effective_genres();
        manga.alt_titles = self.alter.iter().cloned().collect();
        manga.original_language =
            ext_common::metadata::comic_type_language(&self.type_name).map(str::to_owned);
        let mut description = MarkdownDescription::default();
        description.description(self.synopsis.as_deref());

        manga.description = description.build();
        manga.status = match self.status.as_deref() {
            Some("on-going") => 1,
            Some("end") => 2,
            _ => 0,
        };
        manga
    }

    pub(crate) fn to_schapters(&self) -> Vec<SChapter> {
        let path = self.path();
        self.chapters
            .iter()
            .map(|chapter| chapter.to_schapter(&path))
            .collect()
    }
}

fn distinct(names: &[String]) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut kept = Vec::new();
    for name in names {
        let key = name.to_lowercase();
        if !seen.contains(&key) {
            seen.push(key);
            kept.push(name.clone());
        }
    }
    kept
}

struct Chapter {
    chapter: f64,
    created_at: Option<String>,
}

impl Chapter {
    fn parse(value: &Json) -> Result<Self, SourceError> {
        let chapter = value
            .get("chapter")
            .and_then(Json::as_f64)
            .ok_or_else(|| invalid("chapter without a number"))?;
        Ok(Self {
            chapter,
            created_at: optional_str(value, "created_at")?,
        })
    }

    fn to_schapter(&self, series_path: &str) -> SChapter {
        let number = chapter_text(self.chapter);
        SChapter {
            url: format!("{series_path}chapter-{number}/"),
            name: format!("Chapter {number}"),
            number: Some(ext_common::metadata::chapter_number_string(self.chapter)),
            chapter_number: chapter_number(self.chapter),
            scanlator: None,
            date_upload: instant_millis(self.created_at.as_deref()),
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }
}

fn chapter_text(value: f64) -> String {
    format!("{value}")
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "SChapter.chapter_number is f32 (ADR-010)"
)]
fn chapter_number(value: f64) -> f32 {
    value as f32
}

struct Taxonomy {
    name: String,
    type_name: String,
}

impl Taxonomy {
    fn parse(value: &Json) -> Result<Self, SourceError> {
        let taxonomy = value
            .get("taxonomy")
            .ok_or_else(|| invalid("taxonomy relation without a taxonomy"))?;
        Ok(Self {
            name: required_str(taxonomy, "name")?,
            type_name: required_str(taxonomy, "type")?,
        })
    }
}

pub(crate) struct ChapterRoute {
    chapters: Vec<ChapterImages>,
}

impl ChapterRoute {
    pub(crate) fn parse(value: &Json) -> Result<Self, SourceError> {
        let data = value
            .get("data")
            .ok_or_else(|| invalid("chapter route without data"))?;
        Ok(Self {
            chapters: list_field(data, "chapters")?
                .iter()
                .map(ChapterImages::parse)
                .collect::<Result<Vec<_>, _>>()?,
        })
    }

    pub(crate) fn pages(&self) -> Result<Vec<String>, SourceError> {
        let first = self
            .chapters
            .first()
            .ok_or_else(|| invalid("chapter route without chapters"))?;
        let mut entries = first
            .images
            .iter()
            .map(|(key, image)| {
                let order = key
                    .parse::<i64>()
                    .map_err(|error| invalid(&format!("invalid image key {key}: {error}")))?;
                Ok((order, image))
            })
            .collect::<Result<Vec<_>, SourceError>>()?;
        entries.sort_by_key(|(order, _)| *order);
        Ok(entries
            .into_iter()
            .map(|(_, image)| image_url(&image.src))
            .collect())
    }
}

struct ChapterImages {
    images: Vec<(String, Image)>,
}

impl ChapterImages {
    fn parse(value: &Json) -> Result<Self, SourceError> {
        let images = value
            .get("images")
            .and_then(Json::as_object)
            .ok_or_else(|| invalid("chapter without images"))?;
        Ok(Self {
            images: images
                .iter()
                .map(|(key, image)| Ok((key.clone(), Image::parse(image)?)))
                .collect::<Result<Vec<_>, SourceError>>()?,
        })
    }
}

struct Image {
    src: String,
}

impl Image {
    fn parse(value: &Json) -> Result<Self, SourceError> {
        Ok(Self {
            src: required_str(value, "src")?,
        })
    }
}

fn image_url(url: &str) -> String {
    let secure = url.replacen("http://", "https://", 1);
    if secure.contains("imgkomik.xyz") || secure.contains("manhwature.com") {
        secure
    } else {
        secure.replacen("https://", "https://cdn.imgkomik.xyz/", 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(fields: Vec<(&str, Json)>) -> Json {
        Json::Object(
            fields
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
        )
    }

    fn text(value: &str) -> Json {
        Json::String(value.to_owned())
    }

    fn num(value: f64) -> Json {
        Json::Float(value)
    }

    fn array(items: Vec<Json>) -> Json {
        Json::Array(items)
    }

    fn taxonomy(name: &str, type_name: &str) -> Json {
        obj(vec![(
            "taxonomy",
            obj(vec![("name", text(name)), ("type", text(type_name))]),
        )])
    }

    fn series(fields: Vec<(&str, Json)>) -> Series {
        Series::parse(&obj(fields)).unwrap()
    }

    fn basic(type_name: &str) -> Vec<(&'static str, Json)> {
        vec![
            ("title", text("A")),
            ("slug", text("a")),
            ("type", text(type_name)),
        ]
    }

    #[test]
    fn path_keeps_the_sites_own_sections() {
        assert_eq!(series(basic("Manhua")).path(), "/manhua/a/");
        assert_eq!(series(basic("Webtoon")).path(), "/manga/a/");
    }

    #[test]
    fn chapters_use_the_number_as_text() {
        let mut fields = basic("Manhwa");
        fields.push((
            "chapters",
            array(vec![
                obj(vec![
                    ("chapter", num(325.0)),
                    ("created_at", text("1970-01-01T00:00:01Z")),
                ]),
                obj(vec![("chapter", num(12.5))]),
            ]),
        ));
        let chapters = series(fields).to_schapters();
        assert_eq!(chapters.first().unwrap().url, "/manhwa/a/chapter-325/");
        assert_eq!(chapters.first().unwrap().name, "Chapter 325");
        assert_eq!(chapters.first().unwrap().date_upload, 1_000);
        assert_eq!(chapters.get(1).unwrap().url, "/manhwa/a/chapter-12.5/");
        assert_eq!(chapters.get(1).unwrap().date_upload, 0);
    }

    #[test]
    fn details_group_taxonomies_and_drop_unknown() {
        let mut fields = basic("Manhwa");
        fields.push(("alter", text("")));
        fields.push(("status", text("end")));
        fields.push((
            "taxonomy_relation",
            array(vec![
                taxonomy("Drama", "genre"),
                taxonomy("Wang", "author"),
                taxonomy("wang", "author"),
                taxonomy("Unknown", "author"),
                taxonomy("Mina", "artist"),
            ]),
        ));
        let details = series(fields).to_details();
        assert_eq!(details.genre.as_deref(), Some("Manhwa, Drama"));
        assert_eq!(details.author.as_deref(), Some("Wang"));
        assert_eq!(details.artist.as_deref(), Some("Mina"));
        assert_eq!(details.description, None);
        assert_eq!(details.status, 2);
    }

    #[test]
    fn images_pass_through_known_hosts_and_proxy_the_rest() {
        assert_eq!(
            image_url("http://s3.imgkomik.xyz/a.jpg"),
            "https://s3.imgkomik.xyz/a.jpg"
        );
        assert_eq!(
            image_url("https://cdn.manhwature.com/a.jpg"),
            "https://cdn.manhwature.com/a.jpg"
        );
        assert_eq!(
            image_url("https://other.example/a.jpg"),
            "https://cdn.imgkomik.xyz/other.example/a.jpg"
        );
    }

    #[test]
    fn page_list_sorts_images_numerically() {
        let route = ChapterRoute::parse(&obj(vec![(
            "data",
            obj(vec![(
                "chapters",
                array(vec![obj(vec![(
                    "images",
                    obj(vec![
                        (
                            "10",
                            obj(vec![("src", text("https://s3.imgkomik.xyz/10.webp"))]),
                        ),
                        (
                            "2",
                            obj(vec![("src", text("https://s3.imgkomik.xyz/2.webp"))]),
                        ),
                    ]),
                )])]),
            )]),
        )]))
        .unwrap();
        assert_eq!(
            route.pages().unwrap(),
            vec![
                "https://s3.imgkomik.xyz/2.webp",
                "https://s3.imgkomik.xyz/10.webp"
            ]
        );
    }
}
