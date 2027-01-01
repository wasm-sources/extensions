use std::collections::{HashMap, HashSet};

use ext_common::api::{SChapter, SManga, SourceError, UpdateStrategy};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::markdown::{MarkdownDescription, description_from_html};

const ARCHIVE_FORMATS: &[&str] = &["Comic Book ZIP", "Comic Book RAR", "ZIP"];
const IMAGE_FORMATS: &[&str] = &["JPEG", "PNG", "Animated GIF"];
const LENDING_ONLY: &str = "This item is lending-only on the Internet Archive";

#[derive(Deserialize)]
pub(crate) struct SearchDto {
    pub response: SearchResponseDto,
}

#[derive(Deserialize)]
pub(crate) struct SearchResponseDto {
    #[serde(rename = "numFound")]
    pub num_found: i32,
    pub docs: Vec<SearchDocDto>,
}

#[derive(Deserialize)]
pub(crate) struct SearchDocDto {
    identifier: String,
    title: Option<String>,
}

impl SearchDocDto {
    #[must_use]
    pub(crate) fn to_manga(&self, base_url: &str) -> Option<SManga> {
        let title = self.title.as_ref()?;
        Some(SManga {
            url: self.identifier.clone(),
            title: Some(title.clone()),
            thumbnail_url: Some(thumbnail_url(base_url, &self.identifier)),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        })
    }
}

#[derive(Deserialize)]
pub(crate) struct ItemDto {
    pub server: Option<String>,
    pub dir: Option<String>,
    #[serde(default)]
    pub files: Vec<FileDto>,
    pub metadata: Option<MetadataDto>,
    #[serde(default)]
    reviews: Vec<ReviewDto>,
}

impl ItemDto {
    #[must_use]
    pub(crate) fn to_manga(&self, mut manga: SManga, base_url: &str) -> SManga {
        let Some(metadata) = self.metadata.as_ref() else {
            return manga;
        };
        manga.url.clone_from(&metadata.identifier);
        manga.title = Some(metadata.title.clone());
        manga.author = joined(&strings(&metadata.creator));
        manga.genre =
            Some(distinct_subjects(&strings(&metadata.subject))).filter(|genre| !genre.is_empty());
        manga.thumbnail_url = Some(thumbnail_url(base_url, &metadata.identifier));

        let stars: Vec<i32> = self
            .reviews
            .iter()
            .filter_map(|review| review.stars.trim().parse::<i32>().ok())
            .filter(|stars| *stars > 0)
            .collect();
        let average = (!stars.is_empty()).then(|| {
            let total: i32 = stars.iter().sum();
            f64::from(total) / usize_to_f64(stars.len())
        });

        let description = strings(&metadata.description).join("<br>");
        let language = joined(&strings(&metadata.language));
        manga.rating = average.and_then(|v| {
            ext_common::metadata::rating_from_scale(v, 5.0, i32::try_from(stars.len()).ok())
        });
        manga.language = ext_common::metadata::to_manga_language(
            language
                .iter()
                .flat_map(|s| s.split([';', ',']))
                .filter_map(crate::languages::tag),
        );
        manga.extra_info = [
            ("Date", metadata.date.clone()),
            ("Publisher", joined(&strings(&metadata.publisher))),
            ("Contributor", joined(&strings(&metadata.contributor))),
            ("Notes", joined(&strings(&metadata.notes))),
        ]
        .into_iter()
        .filter_map(|(label, value)| {
            Some(ext_common::api::ExtraInfo {
                label: label.to_owned(),
                value: value?,
            })
        })
        .collect();
        manga.description = MarkdownDescription::default()
            .rating(average, 5, Some(stars.len()))
            .info(&[metadata.date.as_deref(), language.as_deref()])
            .text(description_from_html(&description, base_url))
            .field("Publisher", &strings(&metadata.publisher))
            .field("Contributor", &strings(&metadata.contributor))
            .field("Notes", &strings(&metadata.notes))
            .links(&[("License", metadata.licenseurl.as_deref())])
            .build();
        manga
    }

    pub(crate) fn to_chapters(&self) -> Result<Vec<SChapter>, SourceError> {
        let Some(metadata) = self.metadata.as_ref() else {
            return Err(SourceError::Other("missing metadata".to_owned()));
        };
        if metadata.access_restricted.as_deref() == Some("true") {
            return Err(SourceError::Other(LENDING_ONLY.to_owned()));
        }
        let mut entries = self.chapter_entries(metadata);
        entries.sort_by_cached_key(|entry| std::cmp::Reverse(natural_key(&entry.path)));
        Ok(entries
            .into_iter()
            .map(|entry| SChapter {
                url: entry.url.clone(),
                name: entry.name.clone(),
                chapter_number: -1.0,
                scanlator: scanlator_of(&entry.path),
                date_upload: entry.date,
                memo: Map::new(),
                ..Default::default()
            })
            .collect())
    }

    fn chapter_entries(&self, metadata: &MetadataDto) -> Vec<ChapterEntry> {
        let by_name: HashMap<&str, &FileDto> = self
            .files
            .iter()
            .map(|file| (file.name.as_str(), file))
            .collect();
        let books: Vec<&FileDto> = self
            .files
            .iter()
            .filter(|file| file.format.starts_with("Single Page Processed"))
            .collect();
        let derived: HashSet<&str> = books
            .iter()
            .filter_map(|file| file.original.as_deref())
            .collect();

        let mut entries: Vec<ChapterEntry> = books
            .iter()
            .map(|file| {
                let sub_prefix = before_last(&file.name, '_');
                let original = file
                    .original
                    .as_deref()
                    .and_then(|name| by_name.get(name).copied());
                ChapterEntry {
                    name: original
                        .and_then(|original| original.title.clone())
                        .unwrap_or_else(|| after_last(sub_prefix, '/').to_owned()),
                    url: item_url(&metadata.identifier, "details", sub_prefix),
                    date: original.map_or_else(|| file.date(), FileDto::date),
                    path: sub_prefix.to_owned(),
                }
            })
            .collect();

        entries.extend(
            self.files
                .iter()
                .filter(|file| {
                    file.source.as_deref() == Some("original")
                        && ARCHIVE_FORMATS.contains(&file.format.as_str())
                        && !derived.contains(file.name.as_str())
                })
                .map(|file| ChapterEntry {
                    name: file.title.clone().unwrap_or_else(|| {
                        before_last(after_last(&file.name, '/'), '.').to_owned()
                    }),
                    url: item_url(&metadata.identifier, "download", &file.name),
                    date: file.date(),
                    path: file.name.clone(),
                }),
        );

        let mut folders: Vec<&str> = Vec::new();
        let mut groups: HashMap<&str, Vec<&FileDto>> = HashMap::new();
        for file in self.files.iter().filter(|file| file.is_image()) {
            let folder = file.folder();
            if !groups.contains_key(folder) {
                folders.push(folder);
            }
            groups.entry(folder).or_default().push(file);
        }
        entries.extend(folders.into_iter().map(|folder| {
            let images = groups.get(folder).map_or(&[][..], Vec::as_slice);
            let name = after_last(folder, '/');
            ChapterEntry {
                name: if name.is_empty() {
                    "Images".to_owned()
                } else {
                    name.to_owned()
                },
                url: item_url(&metadata.identifier, "download", folder),
                date: images.iter().map(|image| image.date()).max().unwrap_or(0),
                path: folder.to_owned(),
            }
        }));

        entries
    }
}

pub(crate) struct ChapterEntry {
    pub path: String,
    pub name: String,
    pub url: String,
    pub date: i64,
}

fn scanlator_of(path: &str) -> Option<String> {
    let folder = match path.rsplit_once('/') {
        Some((head, _)) => after_last(head, '/'),
        None => "",
    };
    (!folder.is_empty()).then(|| folder.to_owned())
}

fn usize_to_f64(value: usize) -> f64 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "vote counts are small"
    )]
    {
        value as f64
    }
}

fn joined(values: &[String]) -> Option<String> {
    let text = values.join(", ");
    (!text.is_empty()).then_some(text)
}

fn distinct_subjects(values: &[String]) -> String {
    let mut seen: Vec<&str> = Vec::new();
    for subject in values {
        for part in subject.split(';') {
            let part = part.trim();
            if !part.is_empty() && !seen.contains(&part) {
                seen.push(part);
            }
        }
    }
    seen.join(", ")
}

fn strings(values: &[Value]) -> Vec<String> {
    let mut out = Vec::new();
    for value in values {
        match value {
            Value::String(text) => out.push(text.clone()),
            Value::Array(items) => out.extend(strings(items)),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => {}
        }
    }
    out
}

fn as_list(value: Value) -> Vec<Value> {
    match value {
        Value::Array(items) => items,
        Value::Null => Vec::new(),
        other @ (Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_)) => {
            vec![other]
        }
    }
}

fn string_list<'de, D>(deserializer: D) -> Result<Vec<Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(as_list(Value::deserialize(deserializer)?))
}

#[derive(Deserialize)]
pub(crate) struct FileDto {
    pub name: String,
    pub source: Option<String>,
    #[serde(default)]
    pub format: String,
    pub original: Option<String>,
    pub title: Option<String>,
    mtime: Option<String>,
}

impl FileDto {
    #[must_use]
    pub(crate) fn date(&self) -> i64 {
        self.mtime
            .as_deref()
            .and_then(|mtime| mtime.trim().parse::<i64>().ok())
            .map_or(0, |seconds| seconds.saturating_mul(1000))
    }

    #[must_use]
    pub(crate) fn is_image(&self) -> bool {
        self.source.as_deref() == Some("original") && IMAGE_FORMATS.contains(&self.format.as_str())
    }

    #[must_use]
    pub(crate) fn folder(&self) -> &str {
        before_last(&self.name, '/')
    }
}

#[derive(Deserialize)]
pub(crate) struct MetadataDto {
    pub identifier: String,
    pub title: String,
    #[serde(default, deserialize_with = "string_list")]
    creator: Vec<Value>,
    #[serde(default, deserialize_with = "string_list")]
    contributor: Vec<Value>,
    #[serde(default, deserialize_with = "string_list")]
    publisher: Vec<Value>,
    #[serde(default, deserialize_with = "string_list")]
    subject: Vec<Value>,
    #[serde(default, deserialize_with = "string_list")]
    language: Vec<Value>,
    #[serde(default, deserialize_with = "string_list")]
    description: Vec<Value>,
    #[serde(default, deserialize_with = "string_list")]
    notes: Vec<Value>,
    date: Option<String>,
    licenseurl: Option<String>,
    #[serde(rename = "access-restricted-item")]
    access_restricted: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ReviewDto {
    stars: String,
}

#[derive(Deserialize)]
pub(crate) struct BookReaderDto {
    pub data: BookReaderDataDto,
}

#[derive(Deserialize)]
pub(crate) struct BookReaderDataDto {
    #[serde(rename = "brOptions")]
    pub br_options: BookReaderOptionsDto,
}

#[derive(Deserialize)]
pub(crate) struct BookReaderOptionsDto {
    pub data: Vec<Vec<BookReaderPageDto>>,
}

#[derive(Deserialize)]
pub(crate) struct BookReaderPageDto {
    pub uri: String,
}

fn before_last(value: &str, delimiter: char) -> &str {
    value.rsplit_once(delimiter).map_or(value, |(head, _)| head)
}

fn after_last(value: &str, delimiter: char) -> &str {
    value.rsplit_once(delimiter).map_or(value, |(_, tail)| tail)
}

pub(crate) fn natural_key(name: &str) -> String {
    let lower = name.to_lowercase();
    let mut out = String::with_capacity(lower.len() + 8);
    let mut digits = String::new();
    for c in lower.chars() {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        push_padded(&mut out, &mut digits);
        out.push(c);
    }
    push_padded(&mut out, &mut digits);
    out
}

fn push_padded(out: &mut String, digits: &mut String) {
    if digits.is_empty() {
        return;
    }
    out.extend(std::iter::repeat_n(
        '0',
        20usize.saturating_sub(digits.len()),
    ));
    out.push_str(digits);
    digits.clear();
}

fn item_url(identifier: &str, kind: &str, path: &str) -> String {
    let mut url = format!("/{kind}/{}", crate::encode_path_segment(identifier));
    if !path.is_empty() {
        for segment in path.split('/') {
            url.push('/');
            url.push_str(&crate::encode_path_segment(segment));
        }
    }
    url
}

fn thumbnail_url(base_url: &str, identifier: &str) -> String {
    format!("{base_url}/services/img/{identifier}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_key_pads_numbers_so_two_sorts_before_ten() {
        assert!(natural_key("Volume 2") < natural_key("Volume 10"));
        assert!(natural_key("volume 2") < natural_key("Volume 10"));
        assert_eq!(natural_key("c351"), format!("c{:0>20}", 351));
    }

    #[test]
    fn string_list_fields_accept_a_value_or_a_list() {
        let value: Value = serde_json::from_str("\"Action;\\nHorror;\"").unwrap();
        assert_eq!(
            strings(&as_list(value)),
            vec!["Action;\nHorror;".to_owned()]
        );
        let value: Value = serde_json::from_str(r#"["a", "b"]"#).unwrap();
        let values = as_list(value);
        assert_eq!(strings(&values), vec!["a".to_owned(), "b".to_owned()]);
        assert_eq!(distinct_subjects(&strings(&values)), "a, b");
    }

    #[test]
    fn scanlator_is_the_folder_above_the_file() {
        assert_eq!(
            scanlator_of("!Berserk [danke-Empire]{HD}/Berserk v06.cbz").as_deref(),
            Some("!Berserk [danke-Empire]{HD}")
        );
        assert_eq!(scanlator_of("Berserk Artbook"), None);
        assert_eq!(scanlator_of("folder/file.jpg").as_deref(), Some("folder"));
    }

    #[test]
    fn item_urls_split_and_encode_every_path_segment() {
        assert_eq!(
            item_url(
                "manga_Berserk",
                "details",
                "!Berserk [danke-Empire]{HD}/Berserk v06"
            ),
            "/details/manga_Berserk/!Berserk%20[danke-Empire]%7BHD%7D/Berserk%20v06"
        );
        assert_eq!(item_url("x", "download", ""), "/download/x");
    }
}
