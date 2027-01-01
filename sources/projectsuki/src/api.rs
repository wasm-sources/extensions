use std::collections::HashMap;

use ext_common::api::SourceError;
use ext_common::{Net, Request};
use serde::Deserialize;

use crate::extract::{BASE_URL, Book, book_thumbnail_url, book_url};

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(default)]
    data: HashMap<String, BookData>,
}

#[derive(Deserialize)]
struct BookData {
    value: String,
}

pub(crate) async fn fetch_book_search(net: &Net) -> Result<Vec<(String, String)>, SourceError> {
    let request = Request::post(format!("{BASE_URL}/api/book/search"), b"{}".to_vec())
        .header("Content-Type", "application/json")
        .header("X-Requested-With", "XMLHttpRequest")
        .header("Referer", format!("{BASE_URL}/browse"));
    let response = net.send(request).await?.success()?;
    let parsed: SearchResponse = serde_json::from_slice(&response.body)
        .map_err(|error| SourceError::Other(error.to_string()))?;
    Ok(parsed
        .data
        .into_iter()
        .map(|(id, data)| (id, data.value))
        .collect())
}

pub(crate) fn simple_search_mangas_page(books: &[(String, String)], query: &str) -> Vec<Book> {
    let words: Vec<String> = word_regex()
        .find_iter(query)
        .map(|found| found.as_str().to_owned())
        .collect::<std::collections::HashSet<_>>()
        .into_iter()
        .collect();
    let mut matches: Vec<(String, String, usize)> = books
        .iter()
        .map(|(id, title)| {
            let count = words
                .iter()
                .map(|word| count_occurrences(title, word))
                .sum();
            (id.clone(), title.clone(), count)
        })
        .filter(|(_, _, count)| *count > 0)
        .collect();
    matches.sort_by(|left, right| right.2.cmp(&left.2).then_with(|| left.1.cmp(&right.1)));
    matches
        .into_iter()
        .filter_map(|(id, title, _)| {
            Some(Book {
                thumbnail: book_thumbnail_url(&id, "")?,
                raw_title: title,
                url: book_url(&id)?,
            })
        })
        .collect()
}

fn word_regex() -> &'static regex::Regex {
    static REGEX: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        #[expect(clippy::expect_used, reason = "constant valid word regex")]
        regex::Regex::new(r"[0-9A-Za-z]+").expect("static word regex")
    });
    &REGEX
}

fn count_occurrences(title: &str, word: &str) -> usize {
    let haystack: Vec<char> = title.to_lowercase().chars().collect();
    let needle: Vec<char> = word.to_lowercase().chars().collect();
    if needle.is_empty() || needle.len() > haystack.len() {
        return 0;
    }
    let mut count = 0;
    for start in 0..=haystack.len() - needle.len() {
        if haystack.get(start..start + needle.len()) == Some(needle.as_slice()) {
            count += 1;
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_overlapping_occurrences_case_insensitively() {
        assert_eq!(count_occurrences("Banana", "ana"), 2);
        assert_eq!(count_occurrences("AAAA", "aa"), 3);
        assert_eq!(count_occurrences("Hero", "xyz"), 0);
    }

    #[test]
    fn keeps_only_books_that_match_a_word() {
        let books = vec![
            ("1".to_owned(), "Love 4 a Walk".to_owned()),
            ("2".to_owned(), "Unrelated".to_owned()),
            ("3".to_owned(), "True Love".to_owned()),
        ];
        let results = simple_search_mangas_page(&books, "love");
        assert_eq!(results.len(), 2);
        assert_eq!(results.first().unwrap().raw_title, "Love 4 a Walk");
        assert_eq!(results.get(1).unwrap().raw_title, "True Love");
        assert_eq!(
            results.first().unwrap().url.as_str(),
            "https://projectsuki.com/book/1"
        );
        assert_eq!(
            results.first().unwrap().thumbnail.as_str(),
            "https://projectsuki.com/images/gallery/1/thumb"
        );
    }
}
