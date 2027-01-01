use std::collections::HashSet;

use chrono::DateTime;
use ext_common::api::{ExternalLink, ExtraInfo, MangaStats, SChapter, SManga};
use ext_common::metadata::{chapter_number_string, parse_trackers, rating_from_scale};
use serde::Deserialize;
use serde_json::{Map, Value};
use url::Url;

use crate::markdown::MarkdownDescription;
use crate::seroval::SerovalValue;

pub(crate) const FORMATS: &[(&str, &str)] = &[
    ("FOURTH_KOMA", "Ёнкома"),
    ("DOUJINSHI", "Додзинси"),
    ("COMPILATION", "Сборник"),
    ("COLORED", "Цветной"),
    ("SINGLE", "Сингл"),
    ("WEB", "Веб"),
    ("WEBTOON", "Вебтун"),
    ("ARTBOOK", "Артбук"),
    ("LIGHT", "Печать"),
];

pub(crate) const COUNTRIES: &[(&str, &str)] = &[
    ("JAPAN", "Япония"),
    ("CHINA", "Китай"),
    ("KOREA", "Корея"),
    ("RUSSIA", "Россия"),
    ("OTHER", "Другая"),
];

const TRACKERS: &[(&str, &str)] = &[
    ("mangaupdates.com", "MangaUpdates"),
    ("mangabaka.org", "MangaBaka"),
    ("shikimori.one", "Shikimori"),
    ("shikimori.me", "Shikimori"),
    ("myanimelist.net", "MyAnimeList"),
    ("anilist.co", "AniList"),
];

#[derive(Default)]
pub(crate) struct CatalogueInput {
    pub size: i64,
    pub page: i64,
    pub sort: Option<String>,
    pub order_by: Option<String>,
    pub reading_restriction: Option<Vec<String>>,
    pub search: Option<String>,
    pub related_book_id: Option<String>,
    pub labels_include: Option<Vec<String>>,
    pub labels_exclude: Option<Vec<String>>,
    pub strict_label_equal: Option<bool>,
    pub status: Option<Vec<String>>,
    pub country: Option<Vec<String>>,
    pub content_status: Option<Vec<String>>,
    pub formats: Option<Vec<String>>,
    pub average_rating_min: Option<i64>,
    pub average_rating_max: Option<i64>,
    pub year_min: Option<i64>,
    pub year_max: Option<i64>,
    pub chapters_count_min: Option<i64>,
    pub chapters_count_max: Option<i64>,
}

impl CatalogueInput {
    pub(crate) fn to_seroval(&self) -> SerovalValue {
        let mut fields = vec![
            ("size".to_owned(), SerovalValue::Int(self.size)),
            ("page".to_owned(), SerovalValue::Int(self.page)),
        ];
        push_str(&mut fields, "sort", self.sort.as_deref());
        push_str(&mut fields, "orderBy", self.order_by.as_deref());
        push_str_list(
            &mut fields,
            "readingRestriction",
            self.reading_restriction.as_deref(),
        );
        push_str(&mut fields, "search", self.search.as_deref());
        push_str(
            &mut fields,
            "relatedBookId",
            self.related_book_id.as_deref(),
        );
        push_str_list(&mut fields, "labelsInclude", self.labels_include.as_deref());
        push_str_list(&mut fields, "labelsExclude", self.labels_exclude.as_deref());
        if let Some(strict) = self.strict_label_equal {
            fields.push(("strictLabelEqual".to_owned(), SerovalValue::Bool(strict)));
        }
        push_str_list(&mut fields, "status", self.status.as_deref());
        push_str_list(&mut fields, "country", self.country.as_deref());
        push_str_list(&mut fields, "contentStatus", self.content_status.as_deref());
        push_str_list(&mut fields, "formats", self.formats.as_deref());
        push_int(&mut fields, "averageRatingMin", self.average_rating_min);
        push_int(&mut fields, "averageRatingMax", self.average_rating_max);
        push_int(&mut fields, "yearMin", self.year_min);
        push_int(&mut fields, "yearMax", self.year_max);
        push_int(&mut fields, "chaptersCountMin", self.chapters_count_min);
        push_int(&mut fields, "chaptersCountMax", self.chapters_count_max);
        SerovalValue::Object(fields)
    }
}

fn push_str(fields: &mut Vec<(String, SerovalValue)>, key: &str, value: Option<&str>) {
    if let Some(v) = value {
        fields.push((key.to_owned(), SerovalValue::String(v.to_owned())));
    }
}

fn push_int(fields: &mut Vec<(String, SerovalValue)>, key: &str, value: Option<i64>) {
    if let Some(v) = value {
        fields.push((key.to_owned(), SerovalValue::Int(v)));
    }
}

fn push_str_list(fields: &mut Vec<(String, SerovalValue)>, key: &str, value: Option<&[String]>) {
    if let Some(items) = value {
        let arr = items
            .iter()
            .map(|s| SerovalValue::String(s.clone()))
            .collect();
        fields.push((key.to_owned(), SerovalValue::Array(arr)));
    }
}

#[derive(Deserialize)]
pub(crate) struct CatalogueDto {
    pub total: i64,
    pub books: Vec<BookDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BookDto {
    pub id: String,
    pub slug: String,
    pub poster: Option<String>,
    pub name: NameDto,
    #[serde(default)]
    pub alt_names: Vec<AltNameDto>,
    pub description: Option<String>,
    pub status: Option<String>,
    pub country: Option<String>,
    pub year: Option<i64>,
    #[serde(default)]
    pub formats: Vec<String>,
    pub average_rating: Option<f64>,
    pub rating_votes_count: Option<i64>,
    pub views_count: i64,
    pub likes_count: i64,
    #[serde(default)]
    pub labels: Vec<LabelDto>,
    #[serde(default)]
    pub relations: Vec<RelationDto>,
    #[serde(default)]
    pub external_links: Vec<String>,
}

impl BookDto {
    pub(crate) fn to_smanga(&self, title_language: &str) -> SManga {
        let mut memo = Map::new();
        memo.insert("id".to_owned(), Value::String(self.id.clone()));
        SManga {
            url: self.slug.clone(),
            title: Some(self.name.title(title_language).to_owned()),
            thumbnail_url: self.poster.clone(),
            memo,
            ..SManga::default()
        }
    }

    pub(crate) fn to_smanga_details(&self, title_language: &str) -> SManga {
        let mut manga = self.to_smanga(title_language);
        manga.author = publishers(&self.relations, "AUTHOR");
        manga.artist = publishers(&self.relations, "ARTIST");
        manga.status = match self.status.as_deref() {
            Some("ONGOING") => 1,
            Some("DONE") => 2,
            Some("FROZEN") => 6,
            _ => 0,
        };
        manga.genre = Some(self.genres().join(", "));
        manga.original_language = match self.country.as_deref() {
            Some("JAPAN") => Some("ja".to_owned()),
            Some("KOREA") => Some("ko".to_owned()),
            Some("CHINA") => Some("zh".to_owned()),
            Some("RUSSIA") => Some("ru".to_owned()),
            _ => None,
        };
        let title = manga.title.as_deref().unwrap_or_default().to_owned();
        manga.description = self.build_description(&title);
        let votes = self.rating_votes_count.and_then(|v| i32::try_from(v).ok());
        manga.rating = self
            .average_rating
            .filter(|_| self.rating_votes_count != Some(0))
            .and_then(|value| rating_from_scale(value, 10.0, votes));
        manga.stats = MangaStats {
            views: Some(self.views_count),
            likes: Some(self.likes_count),
            followers: None,
        };
        let mut extra_info = Vec::new();
        if let Some(year) = self.year {
            extra_info.push(ExtraInfo {
                label: "Год".to_owned(),
                value: year.to_string(),
            });
        }
        if let Some(mag) = publishers(&self.relations, "MAGAZINE") {
            extra_info.push(ExtraInfo {
                label: "Журнал".to_owned(),
                value: mag,
            });
        }
        if let Some(pub_name) = publishers(&self.relations, "PUBLISHER") {
            extra_info.push(ExtraInfo {
                label: "Издатель".to_owned(),
                value: pub_name,
            });
        }
        manga.extra_info = extra_info;
        let mut alt_titles = Vec::new();
        let main = title.trim();
        for candidate in self
            .name
            .all()
            .into_iter()
            .chain(self.alt_names.iter().map(|a| a.name.as_str()))
        {
            let trimmed = candidate.trim();
            if !trimmed.is_empty()
                && !trimmed.eq_ignore_ascii_case(main)
                && !alt_titles.iter().any(|existing| existing == trimmed)
            {
                alt_titles.push(trimmed.to_owned());
            }
        }
        manga.alt_titles = alt_titles;
        manga.external_links = self
            .external_links
            .iter()
            .filter_map(|link| {
                let url = Url::parse(link).ok()?;
                if !matches!(url.scheme(), "http" | "https") {
                    return None;
                }
                let host = url.host_str()?;
                let stripped = host.strip_prefix("www.").unwrap_or(host);
                let label = lookup(TRACKERS, stripped).unwrap_or(stripped).to_owned();
                Some(ExternalLink {
                    label,
                    url: link.clone(),
                    language: None,
                })
            })
            .collect();
        manga.trackers = parse_trackers(self.external_links.iter().map(String::as_str));
        manga
    }

    fn genres(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for format in &self.formats {
            if let Some(label) = lookup(FORMATS, format)
                && seen.insert(label.to_owned())
            {
                out.push(label.to_owned());
            }
        }
        for kind in ["GENRE", "TAG"] {
            for label in self.labels.iter().filter(|l| l.kind == kind) {
                if seen.insert(label.name.clone()) {
                    out.push(label.name.clone());
                }
            }
        }
        out
    }

    fn build_description(&self, title: &str) -> Option<String> {
        let mut md = MarkdownDescription::default();
        let rating = self
            .average_rating
            .filter(|_| self.rating_votes_count != Some(0));
        md.rating(rating, self.rating_votes_count);

        let year = self.year.map(|y| y.to_string());
        let country = self.country.as_deref().and_then(|c| lookup(COUNTRIES, c));
        let views = format!("Просмотры {}", compact(self.views_count));
        let likes = format!("Лайки {}", compact(self.likes_count));
        md.info(&[year.as_deref(), country, Some(&views), Some(&likes)]);

        md.description(self.description.as_deref());
        md.field("Журнал", publishers(&self.relations, "MAGAZINE").as_deref());
        md.field(
            "Издатель",
            publishers(&self.relations, "PUBLISHER").as_deref(),
        );

        let alts: Vec<String> = self
            .name
            .all()
            .into_iter()
            .chain(self.alt_names.iter().map(|a| a.name.as_str()))
            .filter(|n| *n != title)
            .map(ToOwned::to_owned)
            .collect();
        md.alt_titles(&alts, "Другие названия");

        let links: Vec<(String, String)> = self
            .external_links
            .iter()
            .filter_map(|link| {
                let url = Url::parse(link).ok()?;
                if !matches!(url.scheme(), "http" | "https") {
                    return None;
                }
                let host = url.host_str()?;
                let stripped = host.strip_prefix("www.").unwrap_or(host);
                let name = lookup(TRACKERS, stripped).unwrap_or(stripped).to_owned();
                Some((name, link.clone()))
            })
            .collect();
        md.links(&links, "Внешние трекеры");
        md.build()
    }
}

fn publishers(relations: &[RelationDto], kind: &str) -> Option<String> {
    let mut seen = HashSet::new();
    let names: Vec<&str> = relations
        .iter()
        .filter(|rel| rel.r#type == kind)
        .map(|rel| rel.publisher.name.trim())
        .rev()
        .filter(|name| seen.insert((*name).to_owned()))
        .collect();
    if names.is_empty() {
        None
    } else {
        Some(names.join(", "))
    }
}

fn lookup<'a>(table: &'a [(&str, &str)], key: &str) -> Option<&'a str> {
    table.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "counts fit comfortably in f64 mantissa"
)]
pub(crate) fn compact(count: i64) -> String {
    let (value, suffix) = if count >= 999_500 {
        (count as f64 / 1_000_000.0, 'M')
    } else if count >= 1_000 {
        (count as f64 / 1_000.0, 'k')
    } else {
        return count.to_string();
    };
    let decimals = if value < 10.0 {
        2
    } else {
        usize::from(value < 100.0)
    };
    let formatted = format!("{value:.decimals$}");
    let trimmed = if decimals > 0 {
        formatted.trim_end_matches('0').trim_end_matches('.')
    } else {
        formatted.as_str()
    };
    format!("{trimmed}{suffix}")
}

#[derive(Deserialize)]
pub(crate) struct NameDto {
    pub ru: Option<String>,
    pub en: Option<String>,
    pub original: Option<String>,
}

impl NameDto {
    pub(crate) fn all(&self) -> Vec<&str> {
        [
            self.ru.as_deref(),
            self.en.as_deref(),
            self.original.as_deref(),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    pub(crate) fn title(&self, language: &str) -> &str {
        let preferred = match language {
            "en" => self.en.as_deref(),
            "original" => self.original.as_deref(),
            _ => self.ru.as_deref(),
        };
        preferred
            .or_else(|| self.all().into_iter().next())
            .unwrap_or_default()
    }
}

#[derive(Deserialize)]
pub(crate) struct AltNameDto {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct LabelDto {
    pub kind: String,
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct RelationDto {
    pub r#type: String,
    pub publisher: PublisherDto,
}

#[derive(Deserialize)]
pub(crate) struct PublisherDto {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterListDto {
    pub branches: Vec<BranchDto>,
    pub chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
pub(crate) struct BranchDto {
    pub id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterDto {
    pub id: String,
    pub title: String,
    pub number: f64,
    pub volume: Option<f64>,
    pub created_at: String,
    pub branch_id: String,
    pub publisher_names: Option<String>,
}

impl ChapterDto {
    pub(crate) fn groups(&self) -> Vec<String> {
        self.publisher_names
            .as_deref()
            .unwrap_or_default()
            .split(',')
            .map(|part| part.trim().to_lowercase())
            .collect()
    }

    pub(crate) fn key(&self) -> (Option<u64>, u64) {
        let vol = self.volume.map(canonical_f64_bits);
        (vol, canonical_f64_bits(self.number))
    }

    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "SChapter.chapter_number is f32"
    )]
    pub(crate) fn to_schapter(&self, slug: &str) -> SChapter {
        let name = match self.volume {
            Some(vol) => format!("Том {} {}", format_volume(vol), self.title),
            None => self.title.clone(),
        };
        let date_upload =
            DateTime::parse_from_rfc3339(&self.created_at).map_or(0, |dt| dt.timestamp_millis());
        let mut memo = Map::new();
        memo.insert("slug".to_owned(), Value::String(slug.to_owned()));
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "volume is an integer chapter volume"
        )]
        let volume = self
            .volume
            .filter(|v| v.is_finite())
            .map(|v| (v as i64).to_string());
        SChapter {
            url: self.id.clone(),
            name,
            chapter_number: self.number as f32,
            scanlator: self.publisher_names.clone(),
            date_upload,
            memo,
            volume,
            number: Some(chapter_number_string(self.number)),
            ..Default::default()
        }
    }
}

fn canonical_f64_bits(value: f64) -> u64 {
    if value == 0.0 {
        0.0f64.to_bits()
    } else {
        value.to_bits()
    }
}

fn format_volume(vol: f64) -> String {
    let raw = vol.to_string();
    raw.strip_suffix(".0").unwrap_or(&raw).to_owned()
}

#[derive(Deserialize)]
pub(crate) struct ChapterPagesDto {
    pub pages: Vec<PageDto>,
}

#[derive(Deserialize)]
pub(crate) struct PageDto {
    pub index: i64,
    pub image: String,
}

#[derive(Deserialize)]
pub(crate) struct LabelListItemDto {
    pub id: String,
    pub kind: String,
    pub name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_matches_site_formatting() {
        assert_eq!(compact(0), "0");
        assert_eq!(compact(999), "999");
        assert_eq!(compact(1_090), "1.09k");
        assert_eq!(compact(64_400), "64.4k");
        assert_eq!(compact(182_000), "182k");
        assert_eq!(compact(999_500), "1M");
        assert_eq!(compact(4_060_000), "4.06M");
        assert_eq!(compact(7_300_000), "7.3M");
    }

    #[test]
    fn format_volume_drops_trailing_point_zero() {
        assert_eq!(format_volume(22.0), "22");
        assert_eq!(format_volume(2.5), "2.5");
    }
}
