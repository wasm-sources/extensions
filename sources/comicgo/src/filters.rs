use ext_common::api::{Filter, FilterChange, TriState};
use url::Url;

use crate::dto::{COMIC_TYPES, TAXON_KINDS, Taxon};

const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const SORTS: &[(&str, &str)] = &[
    ("เกี่ยวข้อง", "relevance"),
    ("อัปเดตล่าสุด", "latest"),
    ("ยอดนิยม", "popular"),
    ("คะแนน", "rating"),
    ("บุ๊กมาร์ก", "bookmarks"),
    ("จำนวนตอน", "chapters"),
];

const STATUSES: &[(&str, Option<&str>)] = &[
    ("ทั้งหมด", None),
    ("กำลังอัปเดต", Some("ongoing")),
    ("จบแล้ว", Some("completed")),
    ("พักการอัปเดต", Some("hiatus")),
    ("ยกเลิก", Some("cancelled")),
    ("เร็วๆ นี้", Some("upcoming")),
];

const MIN_CHAPTERS: &[(&str, Option<&str>)] = &[
    ("ทั้งหมด", None),
    ("10+", Some("10")),
    ("50+", Some("50")),
    ("100+", Some("100")),
];

const MIN_RATINGS: &[(&str, Option<&str>)] = &[
    ("ทั้งหมด", None),
    ("7+", Some("7")),
    ("8+", Some("8")),
    ("9+", Some("9")),
];

const TAXA_MATCH: &[(&str, &str)] = &[("มีครบทุกแนว", "all"), ("อย่างน้อย 1 แนว", "any")];

pub(crate) fn group_taxa(taxa: &[Taxon]) -> Vec<(String, Vec<Taxon>)> {
    let mut grouped: Vec<(String, Vec<Taxon>)> = Vec::new();
    for taxon in taxa {
        if let Some((_, list)) = grouped.iter_mut().find(|(kind, _)| kind == &taxon.kind) {
            list.push(taxon.clone());
        } else {
            grouped.push((taxon.kind.clone(), vec![taxon.clone()]));
        }
    }
    grouped
}

pub(crate) fn build_filters(taxa: Option<&[Taxon]>) -> Vec<Filter> {
    let mut filters = vec![
        Filter::Select {
            name: "เรียงตาม".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "สถานะ".to_owned(),
            values: STATUSES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Group {
            name: "ประเภท".to_owned(),
            filters: COMIC_TYPES
                .iter()
                .map(|(_, label)| Filter::CheckBox {
                    name: (*label).to_owned(),
                    default: false,
                })
                .collect(),
        },
        Filter::Select {
            name: "จำนวนตอนขั้นต่ำ".to_owned(),
            values: MIN_CHAPTERS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "คะแนนขั้นต่ำ".to_owned(),
            values: MIN_RATINGS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::CheckBox {
            name: "เฉพาะแปลเอง".to_owned(),
            default: false,
        },
        Filter::CheckBox {
            name: "เฉพาะเนื้อหาผู้ใหญ่ 18+".to_owned(),
            default: false,
        },
    ];

    match taxa {
        Some(items) if !items.is_empty() => {
            filters.push(Filter::Select {
                name: "การจับคู่แนวที่เลือก".to_owned(),
                values: TAXA_MATCH
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            });
            for (kind, options) in group_taxa(items) {
                let name = TAXON_KINDS
                    .iter()
                    .find(|(key, _)| *key == kind.as_str())
                    .map_or(kind.as_str(), |(_, label)| *label);
                filters.push(Filter::Group {
                    name: name.to_owned(),
                    filters: options
                        .into_iter()
                        .map(|taxon| Filter::TriState {
                            name: taxon.name,
                            default: TriState::Ignore,
                        })
                        .collect(),
                });
            }
        }
        _ => {
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: FILTER_HINT.to_owned(),
            });
        }
    }
    filters
}

pub(crate) fn apply_search_filters(
    url: &mut Url,
    filters: &[FilterChange],
    taxa: Option<&[Taxon]>,
) {
    let sort_idx = select_index(filters, 0);
    let sort_val = SORTS.get(sort_idx).map_or("relevance", |(_, v)| *v);
    url.query_pairs_mut().append_pair("sort", sort_val);

    let status_idx = select_index(filters, 1);
    if let Some((_, Some(status))) = STATUSES.get(status_idx) {
        url.query_pairs_mut().append_pair("status", status);
    }

    let mut type_checked = vec![false; COMIC_TYPES.len()];
    for change in filters {
        if change.position == 2
            && let Some(inner) = change.group_change.as_deref()
            && let Ok(idx) = usize::try_from(inner.position)
            && let Some(slot) = type_checked.get_mut(idx)
            && let Some(checked) = inner.check_box_state
        {
            *slot = checked;
        }
    }
    if type_checked.iter().any(|&v| v) {
        let excluded: Vec<&str> = COMIC_TYPES
            .iter()
            .zip(&type_checked)
            .filter_map(|((key, _), &checked)| (!checked).then_some(*key))
            .collect();
        url.query_pairs_mut()
            .append_pair("excludeTypes", &excluded.join(","));
    }

    let min_ch_idx = select_index(filters, 3);
    if let Some((_, Some(val))) = MIN_CHAPTERS.get(min_ch_idx) {
        url.query_pairs_mut().append_pair("minChapters", val);
    }

    let min_rating_idx = select_index(filters, 4);
    if let Some((_, Some(val))) = MIN_RATINGS.get(min_rating_idx) {
        url.query_pairs_mut().append_pair("minRating", val);
    }

    if checkbox_state(filters, 5) {
        url.query_pairs_mut().append_pair("selfTranslated", "1");
    }
    if checkbox_state(filters, 6) {
        url.query_pairs_mut().append_pair("adultOnly", "1");
    }

    let mut included_taxa: Vec<String> = Vec::new();
    let mut excluded_taxa: Vec<String> = Vec::new();
    if let Some(items) = taxa
        && !items.is_empty()
    {
        let match_idx = select_index(filters, 7);
        let match_val = TAXA_MATCH.get(match_idx).map_or("all", |(_, v)| *v);
        url.query_pairs_mut().append_pair("taxaMatch", match_val);

        let groups = group_taxa(items);
        let mut states: Vec<Vec<TriState>> = groups
            .iter()
            .map(|(_, opts)| vec![TriState::Ignore; opts.len()])
            .collect();
        for change in filters {
            if change.position >= 8
                && let Ok(group_idx) = usize::try_from(change.position - 8)
                && let Some(group_states) = states.get_mut(group_idx)
                && let Some(inner) = change.group_change.as_deref()
                && let Ok(opt_idx) = usize::try_from(inner.position)
                && let Some(slot) = group_states.get_mut(opt_idx)
                && let Some(tri) = inner.tri_state
            {
                *slot = tri;
            }
        }
        for ((_, opts), group_states) in groups.iter().zip(states) {
            for (taxon, tri) in opts.iter().zip(group_states) {
                match tri {
                    TriState::Include => included_taxa.push(taxon.slug.clone()),
                    TriState::Exclude => excluded_taxa.push(taxon.slug.clone()),
                    TriState::Ignore => {}
                }
            }
        }
    }

    url.query_pairs_mut()
        .append_pair("taxa", &included_taxa.join(","))
        .append_pair("excludeTaxa", &excluded_taxa.join(","));
}

fn select_index(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|val| usize::try_from(val).ok())
        .unwrap_or(0)
}

fn checkbox_state(filters: &[FilterChange], position: i32) -> bool {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.check_box_state)
        .unwrap_or(false)
}
