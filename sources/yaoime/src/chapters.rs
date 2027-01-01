use std::collections::HashMap;

use ext_common::api::SChapter;
use serde_json::{Map, Value};

use crate::dto::{ChapterGroupDto, ChapterListDto, VariantDto};

pub(crate) const MEMO_SOURCE: &str = "source";

type Language<'a> = (&'a ChapterGroupDto, Vec<&'a VariantDto>);

pub(crate) fn to_chapters(
    list: &ChapterListDto,
    lang: &str,
    dedupe: bool,
    scanlators: &HashMap<String, String>,
) -> Vec<SChapter> {
    let in_lang = in_language(&list.groups, lang);
    if dedupe {
        let deduped = deduplicate(&in_lang, scanlators);
        if !deduped.is_empty() {
            return deduped;
        }
    }
    in_lang
        .iter()
        .flat_map(|(group, variants)| {
            variants.iter().map(|variant| {
                chapter(
                    variant,
                    &group.label,
                    group.number(),
                    group.created_at,
                    group.vol,
                    scanlators,
                )
            })
        })
        .collect()
}

fn in_language<'a>(groups: &'a [ChapterGroupDto], lang: &str) -> Vec<Language<'a>> {
    groups
        .iter()
        .filter_map(|group| {
            let variants: Vec<&VariantDto> = group
                .variants
                .iter()
                .filter(|variant| variant.language() == lang)
                .collect();
            (!variants.is_empty()).then_some((group, variants))
        })
        .collect()
}

fn bucket_key(group: &ChapterGroupDto) -> String {
    format!("{}:{}", group.vol.unwrap_or_default(), group.whole_number())
}

fn group_buckets<'a>(entries: &[&'a Language<'a>]) -> Vec<Vec<&'a Language<'a>>> {
    let mut keys: Vec<String> = Vec::new();
    let mut buckets: Vec<Vec<&Language<'a>>> = Vec::new();
    for entry in entries {
        let key = bucket_key(entry.0);
        if let Some(bucket) = keys
            .iter()
            .position(|known| *known == key)
            .and_then(|index| buckets.get_mut(index))
        {
            bucket.push(entry);
        } else {
            keys.push(key);
            buckets.push(vec![entry]);
        }
    }
    buckets
}

fn deduplicate(in_lang: &[Language<'_>], scanlators: &HashMap<String, String>) -> Vec<SChapter> {
    let numbered: Vec<&Language<'_>> = in_lang
        .iter()
        .filter(|(group, variants)| {
            group.is_numbered() && variants.iter().any(|variant| variant.d == 0)
        })
        .collect();
    let buckets = group_buckets(&numbered);
    let mut volumes_per_number: HashMap<String, usize> = HashMap::new();
    for bucket in &buckets {
        if let Some((first, _)) = bucket.first() {
            *volumes_per_number
                .entry(first.whole_number().to_string())
                .or_default() += 1;
        }
    }
    buckets
        .iter()
        .filter_map(|bucket| {
            let (first, variants) = bucket.iter().min_by(|left, right| {
                let left = left.0.num.unwrap_or_default();
                let right = right.0.num.unwrap_or_default();
                left.total_cmp(&right)
            })?;
            let variant = variants.first()?;
            let number = first.whole_number();
            let volumes = volumes_per_number
                .get(&number.to_string())
                .copied()
                .unwrap_or_default();
            let vol = first.vol.filter(|_| volumes > 1);
            let label = match vol {
                Some(vol) => format!("Vol.{vol} Ch.{number}"),
                None => format!("Ch.{number}"),
            };
            let date = bucket
                .iter()
                .map(|(group, _)| group.created_at)
                .max()
                .unwrap_or_default();
            Some(chapter(
                variant, &label, number, date, first.vol, scanlators,
            ))
        })
        .collect()
}

fn chapter(
    variant: &VariantDto,
    label: &str,
    number: f64,
    date: i64,
    volume: Option<f64>,
    scanlators: &HashMap<String, String>,
) -> SChapter {
    let mut memo = Map::new();
    memo.insert(MEMO_SOURCE.to_owned(), Value::from(variant.s));
    SChapter {
        url: variant.id.to_string(),
        name: label.to_owned(),
        date_upload: date,
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "The legacy chapter_number field requires f32 alongside the full precision number"
        )]
        chapter_number: number as f32,
        number: (number >= 0.).then(|| number.to_string()),
        volume: volume.map(|v| v.trunc().to_string()),
        scanlators: scanlators
            .get(&variant.s.to_string())
            .cloned()
            .into_iter()
            .collect(),
        scanlator: scanlators.get(&variant.s.to_string()).cloned(),
        memo,
        ..Default::default()
    }
}
