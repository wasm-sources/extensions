use ext_common::api::{Filter, FilterChange, SortSelection};
use rand::{Rng, distributions::Alphanumeric};

const SORTS: [(&str, &str); 6] = [
    ("Title", "title"),
    ("Relevance", "relevance"),
    ("Date Added", "created_at"),
    ("Date Released", "released_at"),
    ("Pages", "pages"),
    ("Random", "random"),
];
const DEFAULT: SortSelection = SortSelection {
    index: 3,
    ascending: false,
};
const LIMITS: [&str; 5] = ["6", "12", "24", "36", "48"];
const TERMS: [(&str, &str); 7] = [
    ("Tags", "tag"),
    ("Artists", "artist"),
    ("Magazines", "magazine"),
    ("Publishers", "publisher"),
    ("Parodies", "parody"),
    ("Circles", "circle"),
    ("Events", "event"),
];

pub(crate) fn filters() -> Vec<Filter> {
    let mut result = vec![
        Filter::Sort {
            name: "Sort by".into(),
            values: SORTS.map(|(name, _)| name.to_owned()).into(),
            default: Some(DEFAULT),
        },
        Filter::Select {
            name: "Per page".into(),
            values: LIMITS.map(str::to_owned).into(),
            default: 2,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Separate tags with commas (,)".into(),
        },
        Filter::Header {
            name: "Prepend with dash (-) to exclude".into(),
        },
    ];
    result.extend(TERMS.map(|(name, _)| Filter::Text {
        name: name.into(),
        default: String::new(),
    }));
    result
}

pub(crate) fn search(page: i32, query: &str, changes: &[FilterChange]) -> String {
    let change = |i| {
        changes
            .iter()
            .rev()
            .find(|c| usize::try_from(c.position) == Ok(i))
    };
    let selection = change(0).and_then(|c| c.sort_state).unwrap_or(DEFAULT);
    let sort = usize::try_from(selection.index)
        .ok()
        .and_then(|i| SORTS.get(i))
        .unwrap_or(&SORTS[3])
        .1;
    let limit = change(1)
        .and_then(|c| usize::try_from(c.select_state?).ok())
        .and_then(|i| LIMITS.get(i))
        .unwrap_or(&LIMITS[2]);
    let mut terms = vec![query.trim().to_owned()];
    for (i, (_, namespace)) in TERMS.iter().enumerate() {
        if let Some(text) = change(i + 5).and_then(|c| c.text_state.as_deref()) {
            for term in text.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                let (prefix, tag) = term.strip_prefix('-').map_or(("", term), |s| ("-", s));
                terms.push(format!("{prefix}{namespace}:{}", tag.replace(' ', "_")));
            }
        }
    }
    let mut params = url::form_urlencoded::Serializer::new(String::new());
    params.append_pair("sort", sort);
    if sort == "random" {
        let mut rng = rand::thread_rng();
        let length = rng.gen_range(4..=8);
        let seed: String = rng
            .sample_iter(Alphanumeric)
            .take(length)
            .map(char::from)
            .collect();
        params.append_pair("seed", &seed);
    }
    params
        .append_pair("order", if selection.ascending { "asc" } else { "desc" })
        .append_pair("limit", limit)
        .append_pair("q", &terms.join(" "))
        .append_pair("page", &page.to_string());
    params.finish().replace('+', "%20")
}
