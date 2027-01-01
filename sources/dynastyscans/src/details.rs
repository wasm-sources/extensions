use super::{
    BASE, Chapter, DIRS, DynastyScans, MangaUpdate, Request, Result, SChapter, SManga, Tag, cached,
    cover, error,
};
use ext_common::api::UpdateStrategy;
use scraper::{ElementRef, Html, Node};
use serde::Deserialize;

#[derive(Deserialize)]
struct Series {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    permalink: String,
    tags: Vec<Tag>,
    cover: Option<String>,
    description: Option<String>,
    aliases: Vec<String>,
    taggings: Vec<Item>,
    #[serde(default)]
    total_pages: usize,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Item {
    Chapter(Chapter),
    Header { header: Option<String> },
}

fn names<'a>(ch: &'a Chapter, kind: &str) -> Vec<&'a str> {
    ch.tags
        .iter()
        .filter(|t| t.kind == kind)
        .map(|t| t.name.as_str())
        .collect()
}
fn chapter(ch: &Chapter, name: String) -> SChapter {
    let groups = names(ch, "Scanlator");
    SChapter {
        url: format!("/chapters/{}", ch.permalink),
        name,
        scanlator: (!groups.is_empty()).then(|| groups.join(", ")),
        chapter_number: -1.0,
        date_upload: chrono::NaiveDate::parse_from_str(&ch.released_on, "%Y-%m-%d")
            .ok()
            .and_then(|d| d.and_hms_opt(0, 0, 0))
            .map_or(0, |d| d.and_utc().timestamp_millis()),
        ..SChapter::default()
    }
}
fn chapters(data: &Series) -> Vec<SChapter> {
    let mut header = None;
    let mut out = vec![];
    for item in &data.taggings {
        match item {
            Item::Header { header: h } => header = h.as_deref(),
            Item::Chapter(ch) => {
                let mut name =
                    header.map_or_else(|| ch.title.clone(), |h| format!("{h} {}", ch.title));
                if data.kind != "Series" {
                    name.push_str(" by ");
                    name.push_str(&names(ch, "Author").join(" and "));
                }
                out.push(chapter(ch, name));
            }
        }
    }
    if data.kind != "Doujin" {
        out.reverse();
    }
    out
}

fn escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.trim().chars() {
        if "\\*_[]<".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}
fn html_description(html: &str) -> String {
    let mut decoded = String::new();
    let mut rest = html;
    while let Some((before, after)) = rest.split_once("\\u") {
        decoded.push_str(before);
        if let Some(c) = after
            .get(..4)
            .and_then(|v| u32::from_str_radix(v, 16).ok())
            .and_then(char::from_u32)
        {
            decoded.push(c);
            rest = &after[4..];
        } else {
            decoded.push_str("\\u");
            rest = after;
        }
    }
    decoded.push_str(rest);
    let doc = Html::parse_fragment(&decoded);
    let mut text = String::new();
    for node in doc.root_element().descendants() {
        if node
            .ancestors()
            .filter_map(ElementRef::wrap)
            .any(|e| e.value().name() == "a")
        {
            continue;
        }
        match node.value() {
            Node::Text(t) => text.push_str(&escape_preserving_spaces(t)),
            Node::Element(e) if e.name() == "br" => text.push('\n'),
            Node::Element(e) if matches!(e.name(), "p" | "div") => text.push_str("\n\n"),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    text.trim().to_owned()
}
fn escape_preserving_spaces(t: &str) -> String {
    let mut out = String::new();
    if t.starts_with(char::is_whitespace) {
        out.push(' ');
    }
    out.push_str(&escape(t));
    if !t.trim().is_empty() && t.ends_with(char::is_whitespace) {
        out.push(' ');
    }
    out
}

fn push_unique<T: PartialEq>(items: &mut Vec<T>, v: T) {
    if !items.contains(&v) {
        items.push(v);
    }
}
#[derive(Default)]
struct Metadata<'a> {
    authors: Vec<(&'a str, &'a str)>,
    genres: Vec<&'a str>,
    fields: Vec<(&'a str, Vec<&'a str>)>,
    status: Vec<&'a str>,
}
impl<'a> Metadata<'a> {
    fn field(&mut self, key: &'a str, value: &'a str) {
        if let Some((_, values)) = self.fields.iter_mut().find(|(k, _)| *k == key) {
            push_unique(values, value);
        } else {
            self.fields.push((key, vec![value]));
        }
    }
    fn collect(&mut self, tags: &'a [Tag], nested: bool) {
        for t in tags {
            match t.kind.as_str() {
                "Author" => push_unique(&mut self.authors, (&t.name, &t.permalink)),
                "General" => push_unique(&mut self.genres, &t.name),
                "Series" | "Doujin" | "Anthology" | "Issue" | "Scanlator" if nested => {}
                key => {
                    if !nested && key == "Status" {
                        self.status.push(&t.name);
                    }
                    self.field(key, &t.name);
                }
            }
        }
    }
    fn manga(
        mut self,
        title: &str,
        kind: &str,
        mut sections: Vec<String>,
        aliases: &[String],
    ) -> SManga {
        let mut author = self.authors.iter().map(|a| a.0).collect::<Vec<_>>();
        if kind != "Chapter" && author.len() > 15 {
            for &name in &author {
                self.field("Author", name);
            }
            author.truncate(15);
        }
        let mut byline = author.join(", ");
        if author.len() < self.authors.len() {
            byline.push_str("...");
        }
        let mut fields = vec![format!("**Type:** {kind}")];
        for (k, v) in self.fields {
            fields.push(format!("**{}:** {}", escape(k), escape(&v.join(", "))));
        }
        sections.push(fields.join(" · "));
        let mut titles = vec![];
        for s in aliases.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
            push_unique(&mut titles, escape(s));
        }
        if !titles.is_empty() {
            sections.push(format!("**Aliases:**\n- {}", titles.join("\n- ")));
        }
        let status = [
            ("Ongoing", 1),
            ("Completed", 2),
            ("On Hiatus", 6),
            ("Licensed", 3),
            ("Dropped", 5),
            ("Cancelled", 5),
            ("Not Updated", 5),
            ("Abandoned", 5),
            ("Removed", 5),
        ]
        .into_iter()
        .find(|(s, _)| self.status.contains(s))
        .map_or(0, |(_, code)| code);
        let mut manga = SManga {
            title: Some(title.into()),
            author: Some(byline.clone()),
            artist: Some(byline),
            genre: Some(self.genres.join(", ")),
            description: Some(sections.join("\n\n")),
            status,
            initialized: true,
            ..SManga::default()
        };
        manga.memo.insert(
            "authors".into(),
            serde_json::json!(self.authors.iter().map(|a| a.1).collect::<Vec<_>>()),
        );
        manga
    }
}
fn individual(ch: &Chapter) -> Result<MangaUpdate> {
    let mut meta = Metadata::default();
    meta.collect(&ch.tags, false);
    meta.field("Released", &ch.released_on);
    let mut manga = meta.manga(&ch.title, "Chapter", vec![], &[]);
    manga.status = 2;
    manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
    manga.thumbnail_url = Some(cover(
        &ch.pages.first().ok_or_else(|| error("Missing cover"))?.url,
    )?);
    Ok(MangaUpdate {
        manga,
        chapters: vec![chapter(ch, "Chapter".into())],
        related: None,
    })
}
fn details(data: &Series, limit: usize) -> SManga {
    let mut meta = Metadata::default();
    meta.collect(&data.tags, false);
    for item in &data.taggings {
        if let Item::Chapter(ch) = item {
            meta.collect(&ch.tags, true);
        }
    }
    let mut sections = vec![];
    if limit < data.total_pages {
        sections.push(format!("IMPORTANT: Only first {limit} pages of chapter list will be fetched. You can change this in extension settings."));
    }
    if let Some(html) = &data.description {
        let text = html_description(html);
        if !text.is_empty() {
            sections.push(text);
        }
    }
    meta.manga(&data.name, &data.kind, sections, &data.aliases)
}

impl DynastyScans {
    async fn thumbnail(&self, dir: &str, data: &Series) -> Result<Option<String>> {
        let cached = cached(dir, &data.permalink);
        let Some(file) = &data.cover else {
            return Ok(cached);
        };
        let new = cover(file)?;
        if let Some(old) = &cached
            && let Some((stem, _)) = old.rsplit_once('.')
            && format!("{}.jpg#thumbnail", stem.replace("/original/", "/medium/")) == new
        {
            return Ok(cached);
        }
        if let Some((prefix, file)) = new.split_once("/medium/")
            && prefix.split('/').count() == 8
        {
            let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
            for ext in [
                "jpg", "jpeg", "png", "webp", "jfif", "gif", "JPG", "JPEG", "PNG", "WEBP", "JFIF",
                "GIF",
            ] {
                let url = format!("{prefix}/original/{stem}.{ext}#thumbnail");
                let mut request = Request::get(&url);
                request.method = "HEAD".into();
                if (200..300).contains(&self.send(request).await?.code) {
                    return Ok(Some(url));
                }
            }
        }
        Ok(Some(new))
    }
    pub(super) async fn update(
        &self,
        path: &str,
        mut existing: Vec<SChapter>,
        fetch: bool,
    ) -> Result<MangaUpdate> {
        let (dir, slug) = path
            .trim_start_matches('/')
            .split_once('/')
            .filter(|(d, s)| DIRS.contains(d) && !s.contains('/'))
            .ok_or_else(|| error("Migrate to Dynasty Scans to update url"))?;
        if dir == "chapters" {
            return individual(&self.chapter(slug).await?);
        }
        let url = format!("{BASE}/{dir}/{slug}.json");
        let mut data: Series = self.json(Request::get(&url)).await?;
        let limit = self.limit().parse().unwrap_or(usize::MAX);
        let mut manga = details(&data, limit);
        if fetch {
            for page in 2..=data.total_pages.min(limit) {
                let next: Series = self
                    .json(Request::get(format!("{url}?page={page}")))
                    .await?;
                data.taggings.extend(next.taggings);
            }
            existing = chapters(&data);
        }
        manga.thumbnail_url = self.thumbnail(dir, &data).await?;
        Ok(MangaUpdate {
            manga,
            chapters: existing,
            related: None,
        })
    }
}

#[test]
fn series_and_doujin_chapters() {
    let mut data: Series = serde_json::from_value(serde_json::json!({
        "name":"Example", "type":"Series", "permalink":"example", "aliases":["Alias"],
        "description":r"<p>Read \u0026 enjoy<a>removed</a></p>", "total_pages":3,
        "tags":[{"type":"Status","name":"Ongoing","permalink":"ongoing"}],
        "taggings":[{"header":"Vol 1"},
            {"title":"One","permalink":"one","tags":[{"type":"Author","name":"A","permalink":"a"}]},
            {"header":null},{"title":"Two","permalink":"two","tags":[]}]
    }))
    .unwrap();
    let manga = details(&data, 2);
    assert_eq!(manga.status, 1);
    assert_eq!(manga.author.as_deref(), Some("A"));
    let text = manga.description.unwrap();
    assert!(text.contains("Only first 2 pages"));
    assert!(text.contains("Read & enjoy") && !text.contains("removed"));
    let list = chapters(&data);
    assert_eq!(list.first().unwrap().name, "Two");
    assert_eq!(list.get(1).unwrap().name, "Vol 1 One");
    data.kind = "Doujin".into();
    assert_eq!(chapters(&data).first().unwrap().name, "Vol 1 One by A");
}
