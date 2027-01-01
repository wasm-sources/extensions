use ext_common::api::{Filter, FilterChange, SortSelection, SourceError};
use ext_common::{Net, Request};
use serde::Deserialize;
use url::{Url, form_urlencoded};

use crate::{BASE, error};

const SORTS: [(&str, &str); 4] = [
    ("Latest", "new"),
    ("A-Z", "alphabet"),
    ("Rating", "rating"),
    ("Views", "views"),
];
const TYPES: [(&str, &str); 4] = [
    ("Doujinshi", "4"),
    ("Manga", "52"),
    ("Artist CG", "4798"),
    ("Western", "36278"),
];
const TERMS: [(i32, &str, &str); 7] = [
    (5, "Tags", "manga_tag"),
    (7, "Artists", "artist"),
    (8, "Circles", "circle"),
    (9, "Characters", "character"),
    (10, "Collections", "collection"),
    (11, "Scanlators", "scanlator"),
    (12, "Conventions", "convention"),
];
const DEFAULT_SORT: SortSelection = SortSelection {
    index: 0,
    ascending: false,
};

pub(crate) fn filters() -> Vec<Filter> {
    let text = |name: &str| Filter::Text {
        name: name.into(),
        default: String::new(),
    };
    let header = |name: &str| Filter::Header { name: name.into() };
    let separator = || Filter::Separator {
        name: String::new(),
    };
    let mut filters = vec![
        Filter::Sort {
            name: "Sort by".into(),
            values: SORTS.iter().map(|(name, _)| (*name).into()).collect(),
            default: Some(DEFAULT_SORT),
        },
        Filter::Group {
            name: "Types".into(),
            filters: TYPES
                .iter()
                .map(|(name, _)| Filter::CheckBox {
                    name: (*name).into(),
                    default: true,
                })
                .collect(),
        },
        separator(),
        header("Separate tags with commas (,)"),
        header("Prepend with dash (-) to exclude [ Only for 'Tags' ]"),
        text("Tags"),
        separator(),
    ];
    filters.extend(TERMS.iter().skip(1).map(|&(_, name, _)| text(name)));
    filters.extend([
        separator(),
        header("Filter by year uploaded, for example: (>2024)"),
        text("Uploaded"),
        separator(),
        header("Filter by pages, for example: (>20)"),
        text("Pages"),
    ]);
    filters
}

fn digits(value: &str) -> String {
    value.chars().filter(char::is_ascii_digit).collect()
}

fn page_range(value: &str) -> String {
    let Ok(number) = digits(value).parse::<i32>() else {
        return "1-9999".into();
    };
    let n = number.clamp(1, 9999);
    let next = number.saturating_add(1).clamp(1, 9999);
    let (min, max) = if value.starts_with("<=") {
        (1, n)
    } else if value.starts_with('<') {
        (1, next)
    } else if value.starts_with(">=") || value.starts_with("=>") {
        (n, 9999)
    } else if value.starts_with('>') {
        (next, 9999)
    } else if value.starts_with("=<") {
        (1, 9999)
    } else {
        (n, n)
    };
    format!("{min}-{max}")
}

#[derive(Deserialize)]
struct Results {
    results: Vec<Term>,
}

#[derive(Deserialize)]
struct Term {
    id: i32,
    text: String,
}

async fn tag_id(net: &Net, name: &str, kind: &str) -> Result<String, SourceError> {
    let request_url = format!(
        "{BASE}/wp-admin/admin-ajax.php?action=search_manga_terms&search={name}&taxonomy={kind}"
    )
    .replace("artist", "manga_artist");
    let request_url = Url::parse(&request_url).map_err(|err| error(err.to_string()))?;
    let response = net
        .send(Request::get(request_url.as_str()))
        .await?
        .success()?;
    let results: Results =
        serde_json::from_slice(&response.body).map_err(|err| error(err.to_string()))?;
    let lowered = name.to_lowercase();
    results
        .results
        .into_iter()
        .find(|item| item.text.to_lowercase() == lowered)
        .map(|item| item.id.to_string())
        .ok_or_else(|| error(format!("{kind} not found: {name}")))
}

pub(crate) async fn url(
    net: &Net,
    page: i32,
    query: &str,
    changes: &[FilterChange],
) -> Result<String, SourceError> {
    let mut pairs = vec![
        ("s".to_owned(), query.to_owned()),
        ("title-type".into(), "contains".into()),
    ];
    let mut selected = [true; TYPES.len()];
    for change in changes
        .iter()
        .filter(|change| change.position == 1)
        .filter_map(|change| change.group_change.as_deref())
    {
        if let Some(value) = change.check_box_state
            && let Ok(index) = usize::try_from(change.position)
            && let Some(slot) = selected.get_mut(index)
        {
            *slot = value;
        }
    }
    pairs.extend(
        TYPES
            .into_iter()
            .zip(selected)
            .filter(|(_, enabled)| *enabled)
            .map(|((_, value), _)| ("categories[]".into(), value.into())),
    );
    let input = |position| {
        changes
            .iter()
            .rev()
            .filter(|change| change.position == position)
            .find_map(|change| change.text_state.as_deref())
            .filter(|value| !value.trim().is_empty())
    };
    if let Some(value) = input(18) {
        pairs.push(("pages".into(), page_range(value)));
    }
    if let Some(value) = input(15) {
        let kind = if value.starts_with('>') {
            "after"
        } else if value.starts_with('<') {
            "before"
        } else {
            "in"
        };
        pairs.push(("release-type".into(), kind.into()));
        pairs.push(("release".into(), digits(value)));
    }
    for (position, _, kind) in TERMS {
        if let Some(value) = input(position) {
            for tag in value
                .split(',')
                .map(str::trim)
                .filter(|tag| !tag.is_empty())
            {
                let name = tag.strip_prefix('-').unwrap_or(tag);
                let id = tag_id(net, name, kind).await?;
                let key = if kind == "manga_tag" {
                    if tag.starts_with('-') {
                        "excluding[]".into()
                    } else {
                        "including[]".into()
                    }
                } else {
                    format!("{kind}s[]")
                };
                pairs.push((key, id));
            }
        }
    }
    let sort = changes
        .iter()
        .rev()
        .filter(|change| change.position == 0)
        .find_map(|change| change.sort_state)
        .unwrap_or(DEFAULT_SORT);
    let sort_value = usize::try_from(sort.index)
        .ok()
        .and_then(|index| SORTS.get(index))
        .map_or("new", |&(_, id)| id);
    pairs.push(("sortby".into(), sort_value.into()));
    pairs.push((
        "order".into(),
        if sort.ascending { "asc" } else { "desc" }.into(),
    ));
    let query = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish();
    Ok(format!("{BASE}/page/{page}?{}", query.replace('+', "%20")))
}
