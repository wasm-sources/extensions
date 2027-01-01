use std::sync::LazyLock;

use ext_common::api::{MangasPage, Page, SChapter, SManga, SourceError, UpdateStrategy};
use scraper::Html;
use serde_json::Map;
use url::Url;

use crate::html::{abs_url, jsoup_text, parse_selector, strip_domain};

static INLINE_ESCAPE_RE: LazyLock<Option<regex::Regex>> =
    LazyLock::new(|| regex::Regex::new(r"[\\*_\[\]<]").ok());

#[derive(Default)]
pub(crate) struct Description {
    sections: Vec<String>,
    last_is_inline: bool,
}

impl Description {
    pub(crate) fn info(&mut self, facts: &[Option<String>]) -> &mut Self {
        let text = facts
            .iter()
            .flatten()
            .filter(|fact| !fact.trim().is_empty())
            .map(|fact| escape(fact.trim()))
            .collect::<Vec<_>>()
            .join(" · ");
        self.inline(&text)
    }

    pub(crate) fn field(&mut self, label: &str, values: &[String]) -> &mut Self {
        let joined = values
            .iter()
            .filter(|value| !value.trim().is_empty())
            .map(|value| value.trim())
            .collect::<Vec<_>>()
            .join(", ");
        if joined.is_empty() {
            return self;
        }
        let text = format!("**{}:** {}", escape(label), escape(&joined));
        self.inline(&text)
    }

    fn inline(&mut self, text: &str) -> &mut Self {
        if text.trim().is_empty() {
            return self;
        }
        if self.last_is_inline {
            if let Some(last) = self.sections.last_mut() {
                last.push_str(" · ");
                last.push_str(text);
            }
        } else {
            self.sections.push(text.to_owned());
        }
        self.last_is_inline = true;
        self
    }

    pub(crate) fn build(self) -> Option<String> {
        if self.sections.is_empty() {
            None
        } else {
            Some(self.sections.join("\n\n"))
        }
    }
}

fn escape(text: &str) -> String {
    INLINE_ESCAPE_RE.as_ref().map_or_else(
        || text.to_owned(),
        |re| re.replace_all(text, "\\$0").into_owned(),
    )
}

pub(crate) fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let list_sel = parse_selector("div.post-list")?;
    let list = doc
        .select(&list_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing post list".to_owned()))?;
    let span_sel = parse_selector("span")?;
    let image_sel = parse_selector("div.post-list-image > img")?;
    let mut mangas = Vec::new();
    for element in list
        .child_elements()
        .filter(|child| child.value().name() == "a")
    {
        let title = element
            .select(&span_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing post title".to_owned()))?;
        let thumbnail_url = element
            .select(&image_sel)
            .next()
            .map(|img| abs_url(base, img, "src"));
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, element, "href")),
            title: Some(jsoup_text(title)),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        });
    }
    let next_sel = parse_selector("div.wp-pagenavi > a.nextpostslink")?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

pub(crate) fn parse_details(doc: &Html, base: &Url, url: String) -> Result<SManga, SourceError> {
    let mut extra_info = Vec::new();
    let mut builder = Description::default();
    let number_sel = parse_selector("#post-number")?;
    let number = doc.select(&number_sel).next().map(jsoup_text);
    builder.info(&[number]);
    let mut artist = None;
    let mut author = None;
    let mut genre = None;
    let table_sel = parse_selector("#post-tag > div.post-tag-table")?;
    let tags_sel = parse_selector("div.post-tags > a")?;
    let label_sel = parse_selector("div.post-tag-title")?;
    for table in doc.select(&table_sel) {
        let tags: Vec<String> = table.select(&tags_sel).map(jsoup_text).collect();
        let label = table
            .select(&label_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing tag label".to_owned()))?;
        match label.as_str() {
            "サークル" => artist = Some(tags.join(", ")),
            "作者" => author = Some(tags.join(", ")),
            "内容" => genre = Some(tags.join(", ")),
            _ => {
                builder.field(&label, &tags);
                if !tags.is_empty() {
                    extra_info.push(ext_common::api::ExtraInfo {
                        label,
                        value: tags.join(", "),
                    });
                }
            }
        }
    }
    let title_sel = parse_selector("#post-data > h1")?;
    let title = doc
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing post title".to_owned()))?;
    let image_sel = parse_selector("#post-hentai img")?;
    let thumbnail_url = doc
        .select(&image_sel)
        .next()
        .map(|img| abs_url(base, img, "src"));
    Ok(SManga {
        url,
        title: Some(jsoup_text(title)),
        artist,
        author,
        extra_info,
        description: builder.build(),
        genre,
        status: 2,
        thumbnail_url,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

pub(crate) fn parse_chapter(doc: &Html, url: String) -> Result<SChapter, SourceError> {
    let time_sel = parse_selector("#post-time")?;
    let date_upload = doc
        .select(&time_sel)
        .next()
        .map_or(0, |element| parse_post_date(&jsoup_text(element)));
    Ok(SChapter {
        url,
        name: "単一章".to_owned(),
        number: Some("1".to_owned()),
        chapter_number: 1.0,
        date_upload,
        ..SChapter::default()
    })
}

pub(crate) fn parse_post_date(text: &str) -> i64 {
    static POST_DATE_RE: LazyLock<Option<regex::Regex>> =
        LazyLock::new(|| regex::Regex::new(r"(\d{4})年(\d{1,2})月(\d{1,2})日(\d{1,2})時").ok());
    let Some(caps) = POST_DATE_RE
        .as_ref()
        .and_then(|re| re.captures(text.trim()))
    else {
        return 0;
    };
    let mut parts = [0u32; 4];
    for (index, part) in parts.iter_mut().enumerate() {
        let Some(value) = caps
            .get(index + 1)
            .and_then(|group| group.as_str().parse::<u32>().ok())
        else {
            return 0;
        };
        *part = value;
    }
    let Some(naive) =
        chrono::NaiveDate::from_ymd_opt(i32::try_from(parts[0]).unwrap_or(0), parts[1], parts[2])
            .and_then(|date| date.and_hms_opt(parts[3], 0, 0))
    else {
        return 0;
    };
    chrono::FixedOffset::east_opt(9 * 3600)
        .and_then(|offset| naive.and_local_timezone(offset).single())
        .map_or(0, |date| date.timestamp_millis())
}

pub(crate) fn parse_page_list(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let img_sel = parse_selector("#post-hentai img")?;
    Ok(doc
        .select(&img_sel)
        .enumerate()
        .map(|(index, img)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(abs_url(base, img, "src")),
            music_key: None,
        })
        .collect())
}

pub(crate) fn post_url(response_url: &Url) -> String {
    response_url.path().to_owned()
}

pub(crate) fn add_segments(url: &mut Url, path: &str) -> Result<(), SourceError> {
    let mut segments = url
        .path_segments_mut()
        .map_err(|()| SourceError::Other("base url cannot have path segments".to_owned()))?;
    for segment in path.split('/').filter(|segment| !segment.is_empty()) {
        segments.push(segment);
    }
    segments.push("");
    Ok(())
}
