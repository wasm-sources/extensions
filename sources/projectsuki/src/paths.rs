use std::sync::LazyLock;

use regex::Regex;
use url::Url;

pub(crate) struct PathPattern {
    segments: Vec<Regex>,
}

pub(crate) struct PathMatch {
    matched: bool,
    groups: Vec<Vec<Option<String>>>,
}

impl PathPattern {
    fn new(segments: &[&str]) -> Self {
        Self {
            segments: segments
                .iter()
                .map(|pattern| {
                    #[expect(clippy::expect_used, reason = "constant valid path pattern")]
                    Regex::new(&format!("(?i)^{pattern}$")).expect("static path pattern")
                })
                .collect(),
        }
    }

    pub(crate) fn matches(&self, url: &Url) -> PathMatch {
        let actual: Vec<String> = url.path_segments().map_or_else(Vec::new, |segments| {
            segments
                .filter(|segment| !segment.is_empty())
                .map(str::to_owned)
                .collect()
        });
        if actual.len() != self.segments.len() {
            return PathMatch {
                matched: false,
                groups: Vec::new(),
            };
        }
        let groups: Vec<Vec<Option<String>>> = self
            .segments
            .iter()
            .zip(&actual)
            .map(|(regex, segment)| match regex.captures(segment) {
                Some(captures) => (0..captures.len())
                    .map(|index| captures.get(index).map(|m| m.as_str().to_owned()))
                    .collect(),
                None => vec![None],
            })
            .collect();
        let matched = groups
            .iter()
            .all(|segment| segment.first().is_some_and(Option::is_some));
        PathMatch { matched, groups }
    }
}

impl PathMatch {
    #[must_use]
    pub(crate) fn does_match(&self) -> bool {
        self.matched
    }

    #[must_use]
    pub(crate) fn group(&self, segment: usize, group: usize) -> Option<&str> {
        self.groups
            .get(segment)
            .and_then(|groups| groups.get(group))
            .and_then(Option::as_deref)
    }
}

pub(crate) fn book_pattern() -> &'static PathPattern {
    static PATTERN: LazyLock<PathPattern> = LazyLock::new(|| PathPattern::new(&["book", "(.+)"]));
    &PATTERN
}

pub(crate) fn thumbnail_pattern() -> &'static PathPattern {
    static PATTERN: LazyLock<PathPattern> = LazyLock::new(|| {
        PathPattern::new(&["images", "gallery", "(.+)", r"(\d+-)?thumb(?:\.(.+))?"])
    });
    &PATTERN
}

pub(crate) fn chapter_pattern() -> &'static PathPattern {
    static PATTERN: LazyLock<PathPattern> =
        LazyLock::new(|| PathPattern::new(&["read", "(.+)", "(.+)", "(.+)"]));
    &PATTERN
}

pub(crate) fn page_pattern() -> &'static PathPattern {
    static PATTERN: LazyLock<PathPattern> =
        LazyLock::new(|| PathPattern::new(&["images", "gallery", "(.+)", "(.+)", "(.+)"]));
    &PATTERN
}

pub(crate) fn genre_pattern() -> &'static PathPattern {
    static PATTERN: LazyLock<PathPattern> = LazyLock::new(|| PathPattern::new(&["genre", "(.+)"]));
    &PATTERN
}
