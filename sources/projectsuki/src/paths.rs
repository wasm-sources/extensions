use std::sync::LazyLock;

use regex::Regex;
use url::Url;

pub struct PathPattern {
    segments: Vec<Regex>,
}

pub struct PathMatch {
    matched: bool,
    groups: Vec<Vec<Option<String>>>,
}

impl PathPattern {
    fn new(segments: &[&str]) -> Self {
        Self {
            segments: segments
                .iter()
                .map(|pattern| {
                    // INFALLIBLE: only called with constant valid path patterns
                    #[expect(clippy::expect_used, reason = "constant valid path pattern")]
                    Regex::new(&format!("(?i)^{pattern}$")).expect("static path pattern")
                })
                .collect(),
        }
    }

    pub fn matches(&self, url: &Url) -> PathMatch {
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
        let matched = groups.iter().all(|segment| segment[0].is_some());
        PathMatch { matched, groups }
    }
}

impl PathMatch {
    #[must_use]
    pub fn does_match(&self) -> bool {
        self.matched
    }

    #[must_use]
    pub fn group(&self, segment: usize, group: usize) -> Option<&str> {
        self.groups
            .get(segment)
            .and_then(|groups| groups.get(group))
            .and_then(Option::as_deref)
    }
}

pub fn book_pattern() -> &'static PathPattern {
    static PATTERN: LazyLock<PathPattern> = LazyLock::new(|| PathPattern::new(&["book", "(.+)"]));
    &PATTERN
}

pub fn thumbnail_pattern() -> &'static PathPattern {
    static PATTERN: LazyLock<PathPattern> = LazyLock::new(|| {
        PathPattern::new(&["images", "gallery", "(.+)", r"(\d+-)?thumb(?:\.(.+))?"])
    });
    &PATTERN
}

pub fn chapter_pattern() -> &'static PathPattern {
    static PATTERN: LazyLock<PathPattern> =
        LazyLock::new(|| PathPattern::new(&["read", "(.+)", "(.+)", "(.+)"]));
    &PATTERN
}

pub fn page_pattern() -> &'static PathPattern {
    static PATTERN: LazyLock<PathPattern> =
        LazyLock::new(|| PathPattern::new(&["images", "gallery", "(.+)", "(.+)", "(.+)"]));
    &PATTERN
}

pub fn genre_pattern() -> &'static PathPattern {
    static PATTERN: LazyLock<PathPattern> = LazyLock::new(|| PathPattern::new(&["genre", "(.+)"]));
    &PATTERN
}
