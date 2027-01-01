use std::fmt::Write as _;

use ext_common::api::{Filter, FilterChange, SourceError};
use unicode_normalization::UnicodeNormalization;

use crate::other;

pub(crate) const POPULAR: &str = "avg_rating.desc.nullslast";
pub(crate) const LATEST: &str = "updated_at.desc";
pub(crate) const PAGE_SIZE: i32 = 30;
pub(crate) const CHAPTER_PAGE_SIZE: usize = 1000;

pub(crate) const API_HOST: &str = "supabase.nexusmangas.com";
pub(crate) const MEDIA_PATH: &str = "/functions/v1/read-public-media";

const SITE_API: &str = "https://supabase.nexusmangas.com";
const LIST_COLUMNS: &str = "slug,title,cover_url,status,type";
const DETAIL_COLUMNS: &str = concat!(
    "slug,title,description,cover_url,alternative_title,status,type,author,artist,",
    "demographic,scan:scans(name),work_genres(genres(name))"
);
const CHAPTER_COLUMNS: &str = "id,number,chapter_label,title,published_at,works!work_id!inner()";

type Options = &'static [(&'static str, &'static str)];
const SELECTS: [(&str, Options); 4] = [
    (
        "Ordenar por",
        &[
            ("Melhor avaliados", POPULAR),
            ("Atualizados", LATEST),
            ("Adicionados", "created_at.desc"),
            ("A-Z", "title.asc"),
        ],
    ),
    (
        "Tipo",
        &[
            ("Todos", ""),
            ("Manhwa", "MANHWA"),
            ("Mangá", "MANGA"),
            ("Manhua", "MANHUA"),
            ("Webtoon", "WEBTOON"),
        ],
    ),
    (
        "Status",
        &[
            ("Todos", ""),
            ("Em lançamento", "RELEASING"),
            ("Completo", "COMPLETED"),
            ("Hiato", "HIATUS"),
            ("Cancelado", "CANCELLED"),
        ],
    ),
    (
        "Demografia",
        &[
            ("Todas", ""),
            ("Shounen", "SHOUNEN"),
            ("Seinen", "SEINEN"),
            ("Shoujo", "SHOUJO"),
            ("Josei", "JOSEI"),
        ],
    ),
];

pub(crate) fn filters(genres: Option<&[String]>) -> Vec<Filter> {
    let mut result: Vec<_> = SELECTS
        .iter()
        .map(|(name, options)| Filter::Select {
            name: (*name).to_owned(),
            values: options
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        })
        .collect();
    match genres {
        Some(genres) if !genres.is_empty() => result.push(Filter::Select {
            name: "Gênero".to_owned(),
            values: std::iter::once("Todos".to_owned())
                .chain(genres.iter().cloned())
                .collect(),
            default: 0,
        }),
        Some(_) => {}
        None => {
            result.push(Filter::Separator {
                name: String::new(),
            });
            result.push(Filter::Header {
                name: "Toque em 'Redefinir' para carregar os filtros".to_owned(),
            });
        }
    }
    result
}

pub(crate) fn selection(changes: &[FilterChange], position: i32) -> usize {
    changes
        .iter()
        .rev()
        .find(|change| change.position == position && change.select_state.is_some())
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or_default()
}

pub(crate) fn search(
    page: i32,
    query: &str,
    changes: &[FilterChange],
    genres: &[String],
) -> Result<String, SourceError> {
    let mut values = [""; SELECTS.len()];
    for ((position, (_, options)), value) in (0..).zip(SELECTS).zip(&mut values) {
        *value = options
            .get(selection(changes, position))
            .ok_or_else(|| other("invalid select state"))?
            .1;
    }
    let [order, kind, status, demographic] = values;
    let genre = selection(changes, 4)
        .checked_sub(1)
        .and_then(|index| genres.get(index))
        .map_or("", String::as_str);
    Ok(works(page, order, query, kind, status, demographic, genre))
}

pub(crate) fn works(
    page: i32,
    order: &str,
    query: &str,
    kind: &str,
    status: &str,
    demographic: &str,
    genre: &str,
) -> String {
    let mut url = endpoint("/rest/v1/works");
    let join = if genre.trim().is_empty() {
        ""
    } else {
        ",work_genres!inner(genres!inner(name))"
    };
    let offset = page.wrapping_sub(1).wrapping_mul(PAGE_SIZE);
    append(&mut url, "select", &format!("{LIST_COLUMNS}{join}"));
    append(&mut url, "order", &format!("{order},id.desc"));
    append(&mut url, "limit", &PAGE_SIZE.to_string());
    append(&mut url, "offset", &offset.to_string());
    if let Some(pattern) = search_pattern(query) {
        append(
            &mut url,
            "or",
            &format!("(title.imatch.{pattern},alternative_title.imatch.{pattern})"),
        );
    }
    append(
        &mut url,
        "type",
        &if kind.trim().is_empty() {
            "neq.NOVEL".to_owned()
        } else {
            format!("eq.{kind}")
        },
    );
    for (key, value) in [
        ("status", status),
        ("demographic", demographic),
        ("work_genres.genres.name", genre),
    ] {
        if !value.trim().is_empty() {
            append(&mut url, key, &format!("eq.{value}"));
        }
    }
    url
}

pub(crate) fn detail(slug: &str) -> String {
    let mut url = endpoint("/rest/v1/works");
    append(&mut url, "select", DETAIL_COLUMNS);
    append(&mut url, "slug", &format!("eq.{slug}"));
    append(&mut url, "limit", "1");
    url
}

pub(crate) fn chapters(slug: &str, offset: usize) -> String {
    let mut url = endpoint("/rest/v1/chapters");
    append(&mut url, "select", CHAPTER_COLUMNS);
    append(&mut url, "works.slug", &format!("eq.{slug}"));
    append(&mut url, "order", "sort_order.desc,id.desc");
    append(&mut url, "limit", &CHAPTER_PAGE_SIZE.to_string());
    append(&mut url, "offset", &offset.to_string());
    url
}

pub(crate) fn chapter_id(slug: &str, number: &str) -> String {
    let mut url = endpoint("/rest/v1/chapters");
    append(&mut url, "select", "id,works!work_id!inner()");
    append(&mut url, "works.slug", &format!("eq.{slug}"));
    append(&mut url, "number", &format!("eq.{number}"));
    append(&mut url, "limit", "1");
    url
}

pub(crate) fn genres() -> String {
    endpoint("/rest/v1/genres?select=name&order=name.asc&limit=200")
}

pub(crate) fn reader() -> String {
    endpoint("/functions/v1/read-chapter")
}

pub(crate) fn cover(key: &str) -> String {
    let mut url = endpoint(MEDIA_PATH);
    append(&mut url, "key", key);
    url
}

fn endpoint(path: &str) -> String {
    format!("{SITE_API}{path}")
}

fn append(url: &mut String, key: &str, value: &str) {
    url.push(if url.contains('?') { '&' } else { '?' });
    url.push_str(key);
    url.push('=');
    for byte in value.bytes() {
        if (0x21..0x7f).contains(&byte) && !b"!\"#$%&'()+,/:;<=>?@[]\\^`{|}~".contains(&byte) {
            url.push(char::from(byte));
        } else {
            let _formatted = write!(url, "%{byte:02X}");
        }
    }
}

fn search_pattern(query: &str) -> Option<String> {
    let query = query.nfc().collect::<String>().to_lowercase();
    let query = query.trim();
    if query.is_empty() {
        return None;
    }
    let mut pattern = String::from("\"");
    for (index, word) in query
        .split([' ', '\t', '\r', '\n', '\x0b', '\x0c'])
        .filter(|word| !word.is_empty())
        .enumerate()
    {
        if index > 0 {
            pattern.push_str("[[:space:]]+");
        }
        for ch in word.chars() {
            if let Some(class) = accent_class(ch) {
                pattern.push('[');
                pattern.push_str(class);
                if !class.contains(ch) {
                    pattern.push(ch);
                }
                pattern.push(']');
            } else {
                if ".*+?^${}()|[]\\".contains(ch) {
                    pattern.push_str("\\\\");
                }
                if ch == '"' {
                    pattern.push('\\');
                }
                pattern.push(ch);
            }
        }
    }
    pattern.push('"');
    Some(pattern)
}

fn accent_class(ch: char) -> Option<&'static str> {
    match ch.to_string().nfd().next()? {
        'a' => Some("aàáâãäå"),
        'e' => Some("eèéêë"),
        'i' => Some("iìíîï"),
        'o' => Some("oòóôõö"),
        'u' => Some("uùúûü"),
        'c' => Some("cç"),
        'n' => Some("nñ"),
        'y' => Some("yýÿ"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_accents_whitespace_and_regex_metacharacters() {
        assert_eq!(
            search_pattern("  A\u{30a} \t O\u{308}?!  ").as_deref(),
            Some(r#""[aàáâãäå][[:space:]]+[oòóôõö]\\?!""#)
        );
    }

    #[test]
    fn encodes_nested_postgrest_values() {
        let mut url = "https://example.com".to_owned();
        append(&mut url, "select", "x!inner(key)");
        append(&mut url, "key", "a + b/c");
        assert_eq!(
            url,
            "https://example.com?select=x%21inner%28key%29&key=a%20%2B%20b%2Fc"
        );
    }
}
