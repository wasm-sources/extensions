use std::sync::LazyLock;

use regex::Regex;

static PAGE_FILE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)^([0-9]+)([a-z]?)\.(jpe?g|png|gif)$").ok());
static COVER_FILE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)^cover\.(?:jpe?g|png|gif)$").ok());
static BACK_FILE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)^back\.(?:jpe?g|png|gif)$").ok());

struct Numbered {
    number: u64,
    suffix: String,
    extension: String,
    value: String,
}

fn numbered(files: &[String]) -> Vec<Numbered> {
    let Some(re) = PAGE_FILE.as_ref() else {
        return Vec::new();
    };
    let mut matched: Vec<Numbered> = files
        .iter()
        .filter_map(|file| {
            let caps = re.captures(file)?;
            Some(Numbered {
                number: caps.get(1)?.as_str().parse().ok()?,
                suffix: caps
                    .get(2)
                    .map_or_else(String::new, |m| m.as_str().to_owned()),
                extension: caps
                    .get(3)
                    .map_or_else(String::new, |m| m.as_str().to_lowercase()),
                value: file.clone(),
            })
        })
        .collect();
    matched.sort_by(|a, b| {
        a.number
            .cmp(&b.number)
            .then_with(|| a.suffix.cmp(&b.suffix))
            .then_with(|| (a.extension == "png").cmp(&(b.extension == "png")))
    });
    matched
}

fn first_matching(files: &[String], pattern: Option<&Regex>) -> Option<String> {
    let re = pattern?;
    files.iter().find(|file| re.is_match(file)).cloned()
}

#[must_use]
pub(crate) fn page_files(files: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut pages = Vec::new();
    if let Some(cover) = first_matching(files, COVER_FILE.as_ref()) {
        pages.push(cover);
    }
    for entry in numbered(files) {
        if seen.insert((entry.number, entry.suffix.clone())) {
            pages.push(entry.value);
        }
    }
    if let Some(back) = first_matching(files, BACK_FILE.as_ref()) {
        pages.push(back);
    }
    pages
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn orders_pages_by_number_then_suffix() {
        let files = list(&[
            "002.jpg",
            "001b.png",
            "001a.jpg",
            "001.jpg",
            "cover.jpg",
            "back.png",
        ]);
        assert_eq!(
            page_files(&files),
            list(&[
                "cover.jpg",
                "001.jpg",
                "001a.jpg",
                "001b.png",
                "002.jpg",
                "back.png"
            ])
        );
    }

    #[test]
    fn keeps_the_png_only_when_there_is_no_jpg() {
        let files = list(&["001.png", "001.jpg"]);
        assert_eq!(page_files(&files), list(&["001.jpg"]));
    }

    #[test]
    fn ignores_files_that_are_not_pages() {
        let files = list(&["008_pun.png", "pages_part1.zip", "?C=N;O=D", "010.JPG"]);
        assert_eq!(page_files(&files), list(&["010.JPG"]));
    }
}
