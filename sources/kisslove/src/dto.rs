use ext_common::api::SManga;
use scraper::{ElementRef, Html, Node};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PagedManga {
    pub current_page: i64,
    pub items: Vec<Manga>,
    pub total_pages: i64,
}

#[derive(Deserialize)]
pub(crate) struct Manga {
    pub artists: Option<String>,
    pub authors: Option<String>,
    #[serde(default)]
    pub chapters: Vec<Chapter>,
    pub cover: String,
    #[serde(default)]
    pub description: String,
    pub genres: Option<String>,
    #[serde(rename = "m_status")]
    pub m_status: i64,
    pub name: String,
    #[serde(rename = "other_name")]
    pub other_name: Option<String>,
    pub slug: String,
}

impl Manga {
    pub(crate) fn to_s_manga(&self) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.name.clone()),
            thumbnail_url: Some(self.cover.clone()),
            artist: self.artists.clone(),
            author: self.authors.clone(),
            alt_titles: self.other_name.iter().cloned().collect(),
            description: Some(description(&self.description, self.other_name.as_deref())),
            genre: self.genres.as_deref().map(split_genres),
            status: status(self.m_status),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListPagedManga {
    pub current_page: i64,
    pub items: Vec<MangaEntry>,
    pub total_pages: i64,
}

#[derive(Deserialize)]
pub(crate) struct MangaEntry {
    pub artists: Option<String>,
    pub authors: Option<String>,
    pub cover: String,
    #[serde(default)]
    pub description: String,
    pub genres: Option<Vec<String>>,
    #[serde(rename = "m_status")]
    pub m_status: i64,
    pub name: String,
    #[serde(rename = "other_name")]
    pub other_name: Option<String>,
    pub slug: String,
}

impl MangaEntry {
    pub(crate) fn to_s_manga(&self) -> SManga {
        SManga {
            url: self.slug.clone(),
            title: Some(self.name.clone()),
            thumbnail_url: Some(self.cover.clone()),
            artist: self.artists.clone(),
            author: self.authors.clone(),
            alt_titles: self.other_name.iter().cloned().collect(),
            description: Some(description(&self.description, self.other_name.as_deref())),
            genre: self.genres.as_deref().map(join_genres),
            status: status(self.m_status),
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    #[serde(rename = "chapter")]
    pub number: f64,
    pub id: i64,
    #[serde(rename = "last_update")]
    pub last_update: Option<String>,
    pub name: Option<String>,
}

impl Chapter {
    pub(crate) fn chapter_name(&self) -> String {
        self.name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map_or_else(|| format!("Chapter {}", double(self.number)), str::to_owned)
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterContent {
    #[serde(default)]
    pub content: String,
}

#[derive(Deserialize)]
pub(crate) struct Genre {
    pub name: String,
}

pub(crate) fn html_text(raw: &str) -> String {
    let doc = Html::parse_document(raw);
    let mut text = String::new();
    append_text(doc.root_element(), &mut text);
    collapse(&text)
}

fn is_html_space(ch: char) -> bool {
    matches!(
        ch,
        ' ' | '\t' | '\n' | '\r' | '\u{0c}' | '\u{1c}'..='\u{1f}' | '\u{a0}'
    )
}

fn is_block(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "caption"
            | "dd"
            | "details"
            | "dialog"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "li"
            | "main"
            | "menu"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "summary"
            | "table"
            | "tbody"
            | "td"
            | "th"
            | "thead"
            | "tfoot"
            | "tr"
            | "ul"
    )
}

fn append_text(element: ElementRef<'_>, text: &mut String) {
    for node in element.children() {
        match node.value() {
            Node::Text(node) => {
                text.extend(
                    node.text
                        .chars()
                        .filter(|ch| !matches!(ch, '\u{200b}' | '\u{ad}' | '\u{feff}')),
                );
            }
            Node::Element(tag) if !matches!(tag.name(), "script" | "style") => {
                let block = is_block(tag.name()) || tag.name() == "br";
                if block {
                    text.push(' ');
                }
                if let Some(child) = ElementRef::wrap(node) {
                    append_text(child, text);
                }
                if block {
                    text.push(' ');
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

fn collapse(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;
    for ch in raw.chars() {
        if is_html_space(ch) {
            pending_space = true;
            continue;
        }
        if pending_space && !out.is_empty() {
            out.push(' ');
        }
        pending_space = false;
        out.push(ch);
    }
    out
}

pub(crate) fn double(value: f64) -> String {
    if value.fract() == 0.0 && value.is_finite() {
        format!("{value:.1}")
    } else {
        format!("{value}")
    }
}

fn description(raw: &str, other_name: Option<&str>) -> String {
    format!("{}\n\n{}", html_text(raw), other_name.unwrap_or_default())
}

fn status(m_status: i64) -> i32 {
    if m_status == 1 { 2 } else { 1 }
}

fn split_genres(raw: &str) -> String {
    join_genres(&raw.split(',').map(str::to_owned).collect::<Vec<_>>())
}

fn join_genres(genres: &[String]) -> String {
    genres
        .iter()
        .map(|genre| genre.trim().to_owned())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_collapse_follows_jsoup_whitespace() {
        assert_eq!(collapse("  a \t\n b  "), "a b");
        assert_eq!(collapse("a\u{a0}b"), "a b");
        assert_eq!(collapse("a\u{3000}b"), "a\u{3000}b");
        assert_eq!(
            html_text("<p>first</p><p>second<br>third</p>"),
            "first second third"
        );
        assert_eq!(html_text("plain &amp; simple"), "plain & simple");
    }

    #[test]
    fn descriptions_collapse_html_and_append_the_other_name() {
        assert_eq!(
            description("First line\nand <b>second</b>  ", Some("Alt")),
            "First line and second\n\nAlt"
        );
        assert_eq!(description("", Some("")), "\n\n");
        assert_eq!(description("", None), "\n\n");
    }

    #[test]
    fn chapter_names_default_to_the_kotlin_double_text() {
        let named = Chapter {
            number: 12.0,
            id: 1,
            last_update: None,
            name: Some("  ".to_owned()),
        };
        assert_eq!(named.chapter_name(), "Chapter 12.0");
        let unnamed = Chapter {
            number: 1201.5,
            id: 2,
            last_update: None,
            name: Some("Prologue".to_owned()),
        };
        assert_eq!(unnamed.chapter_name(), "Prologue");
        assert_eq!(double(1201.0), "1201.0");
        assert_eq!(double(0.5), "0.5");
    }

    #[test]
    fn genres_are_trimmed_and_joined_with_commas() {
        assert_eq!(
            split_genres("Action, Drama ,Romance"),
            "Action, Drama, Romance"
        );
        assert_eq!(
            join_genres(&["Action".to_owned(), " Drama".to_owned()]),
            "Action, Drama"
        );
    }

    #[test]
    fn completed_status_maps_to_the_completed_constant() {
        assert_eq!(status(1), 2);
        assert_eq!(status(2), 1);
    }
}
