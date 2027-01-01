use scraper::Html;
use serde::Deserialize;

use ext_common::api::{SChapter, SManga, SourceError, UpdateStrategy};

use crate::html::{abs_url, element_text, parse_selector};
use crate::markdown::MarkdownDescription;
use crate::text::{is_arabic, to_original_size};

const SERIES_SUFFIX: &str = "- القصة";
const GENRES_HEADING: &str = "التصنيف:";
const STORY_HEADING: &str = "القصة:";
pub(crate) const SERIES_SENTENCE: &str = "جميع الفصول";

#[derive(Clone, Deserialize)]
pub(crate) struct FeedResponse {
    feed: Feed,
}

#[derive(Clone, Deserialize)]
struct Feed {
    #[serde(rename = "openSearch$totalResults")]
    total_results: Option<Text>,
    #[serde(default)]
    entry: Option<Vec<Entry>>,
}

#[derive(Clone, Deserialize)]
struct Text {
    #[serde(rename = "$t")]
    t: String,
}

impl FeedResponse {
    pub(crate) fn entries(&self) -> &[Entry] {
        self.feed.entry.as_deref().unwrap_or_default()
    }

    pub(crate) fn total(&self) -> Result<i32, SourceError> {
        let total =
            self.feed.total_results.as_ref().ok_or_else(|| {
                SourceError::Other("java.lang.NullPointerException: null".to_owned())
            })?;
        total
            .t
            .trim()
            .parse::<i32>()
            .map_err(|error| SourceError::Other(error.to_string()))
    }
}

#[derive(Clone, Deserialize)]
pub(crate) struct Entry {
    title: Text,
    published: Text,
    link: Vec<Link>,
    category: Option<Vec<Category>>,
    content: Option<Text>,
    #[serde(rename = "media$thumbnail")]
    thumbnail: Option<Thumbnail>,
}

#[derive(Clone, Deserialize)]
struct Link {
    rel: String,
    href: String,
}

#[derive(Clone, Deserialize)]
struct Category {
    term: String,
}

#[derive(Clone, Deserialize)]
struct Thumbnail {
    url: String,
}

impl Entry {
    pub(crate) fn path(&self) -> Result<String, SourceError> {
        let alternate = self
            .link
            .iter()
            .find(|link| link.rel == "alternate")
            .ok_or_else(|| {
                SourceError::Other("java.util.NoSuchElementException: List is empty.".to_owned())
            })?;
        let url = url::Url::parse(&alternate.href)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(url.path().to_owned())
    }

    pub(crate) fn html(&self) -> Option<&str> {
        self.content.as_ref().map(|content| content.t.as_str())
    }

    pub(crate) fn is_series(&self) -> bool {
        self.title.t.trim().ends_with(SERIES_SUFFIX)
    }

    pub(crate) fn series_label(&self) -> Option<&str> {
        self.labels().into_iter().find(|label| !is_arabic(label))
    }

    fn labels(&self) -> Vec<&str> {
        self.category
            .iter()
            .flatten()
            .map(|category| category.term.as_str())
            .collect()
    }

    pub(crate) fn to_smanga(&self) -> Result<SManga, SourceError> {
        let title = self
            .title
            .t
            .trim()
            .trim_end_matches(SERIES_SUFFIX)
            .trim()
            .to_owned();
        let series_label = self.series_label();
        let genres: Vec<&str> = self
            .labels()
            .into_iter()
            .filter(|label| Some(*label) != series_label)
            .collect();
        let genre = if genres.is_empty() {
            None
        } else {
            Some(genres.join(", "))
        };
        Ok(SManga {
            url: self.path()?,
            title: Some(title),
            artist: None,
            author: None,
            description: None,
            genre,
            status: 0,
            thumbnail_url: self
                .thumbnail
                .as_ref()
                .map(|thumbnail| to_original_size(&thumbnail.url)),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: serde_json::Map::new(),
            ..Default::default()
        })
    }

    pub(crate) fn to_detailed_smanga(&self) -> Result<SManga, SourceError> {
        let mut manga = self.to_smanga()?;
        let html = self
            .html()
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?;
        let fragment = Html::parse_fragment(html);
        let text = element_text(fragment.root_element());
        let names = text
            .split_once(GENRES_HEADING)
            .map_or_else(String::new, |(before, _)| before.trim().to_owned());
        let arabic_start = crate::text::arabic_start(&names);
        let chapters_link = fragment
            .select(&parse_selector("a[href*=\"/search/label/\"]")?)
            .next()
            .map(element_text);
        let story = text
            .split_once(STORY_HEADING)
            .map_or_else(String::new, |(_, after)| after.to_owned());
        let story = chapters_link.as_ref().map_or_else(
            || story.clone(),
            |link| {
                story
                    .split_once(link.as_str())
                    .map_or_else(|| story.clone(), |(before, _)| before.to_owned())
            },
        );
        let mut description = MarkdownDescription::default();
        description.description(Some(story.trim()));
        let title = manga.title.clone().unwrap_or_default();
        let alternatives = [
            names
                .get(..arabic_start)
                .unwrap_or_default()
                .trim()
                .to_owned(),
            names
                .get(arabic_start..)
                .unwrap_or_default()
                .trim()
                .trim_end_matches('.')
                .to_owned(),
        ]
        .into_iter()
        .filter(|alternative| {
            !alternative.is_empty() && alternative.to_lowercase() != title.to_lowercase()
        })
        .collect::<Vec<_>>();
        description.alt_titles(&alternatives, "Alternative Names");
        manga.alt_titles = alternatives;
        manga.description = description.build();
        if let Some(image) = fragment.select(&parse_selector("img")?).next() {
            manga.thumbnail_url = Some(to_original_size(&abs_url(image, "src", None)));
        }
        Ok(manga)
    }

    pub(crate) fn to_schapter(&self) -> Result<SChapter, SourceError> {
        Ok(SChapter {
            url: self.path()?,
            name: self.title.t.trim().to_owned(),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: parse_published(&self.published.t),
            memo: serde_json::Map::new(),
            ..Default::default()
        })
    }
}

fn parse_published(raw: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(raw).map_or(0, |moment| moment.timestamp_millis())
}
