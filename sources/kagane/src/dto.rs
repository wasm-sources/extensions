use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

use ext_common::api::{SChapter, SManga, SourceError, UpdateStrategy};
use regex::Regex;
use scraper::{Html, Node};
use serde::Deserialize;
use serde_json::{Map, Value};

static BRACKET_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    // INFALLIBLE: static regex literal
    #[expect(clippy::unwrap_used, reason = "static regex literal is valid")]
    Regex::new(r"(\([^()]*\)|\[[^\[\]]*\])\s*$").unwrap()
});

static METADATA_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    // INFALLIBLE: static regex literal
    #[expect(clippy::unwrap_used, reason = "static regex literal is valid")]
    Regex::new(r"(?:\s*\{[^{}]*\})+\s*$").unwrap()
});

static CHAPTER_GROUP_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    // INFALLIBLE: static regex literal
    #[expect(clippy::unwrap_used, reason = "static regex literal is valid")]
    Regex::new(r"(?i)^Chapter\s+.*(?:-\s*Volume\s+.*\(([^()]+)\)|\[([^\[\]]+)\])\s*$").unwrap()
});

#[derive(Clone, Deserialize)]
pub struct GenreDto {
    pub id: String,
    pub genre_name: String,
}

#[derive(Clone, Deserialize)]
pub struct TagDto {
    pub id: String,
    pub tag_name: String,
}

#[derive(Clone, Deserialize)]
pub struct SourcesDto {
    pub sources: Vec<SourceDto>,
}

#[derive(Clone, Deserialize)]
pub struct SourceDto {
    pub source_id: String,
    pub source_type: String,
    pub title: String,
}

#[derive(Clone)]
pub struct MetadataDto {
    pub genres: HashMap<String, String>,
    pub tags: HashMap<String, String>,
    pub sources: Vec<SourceDto>,
}

impl MetadataDto {
    pub fn sorted_genres(&self) -> Vec<(String, String)> {
        let mut list: Vec<(String, String)> = self
            .genres
            .iter()
            .map(|(id, name)| (id.clone(), name.clone()))
            .collect();
        list.sort_by(|a, b| a.1.cmp(&b.1));
        list
    }

    pub fn sorted_sources(&self, display_mode: &str) -> Vec<(String, String)> {
        let mut list: Vec<(String, String)> = self
            .sources
            .iter()
            .filter(|s| {
                if display_mode == "official" {
                    s.source_type.eq_ignore_ascii_case("Official")
                } else {
                    true
                }
            })
            .map(|s| (s.source_id.clone(), s.title.clone()))
            .collect();
        list.sort_by(|a, b| a.1.cmp(&b.1));
        list
    }

    pub fn source_map(&self) -> HashMap<String, String> {
        self.sources
            .iter()
            .map(|s| (s.source_id.clone(), s.title.clone()))
            .collect()
    }

    pub fn genre_pref_map(&self) -> BTreeMap<String, String> {
        self.sorted_genres()
            .into_iter()
            .map(|(id, name)| {
                let mut chars = name.chars();
                let capitalized = match chars.next() {
                    Some(first) => first.to_uppercase().to_string() + chars.as_str(),
                    None => String::new(),
                };
                (id, capitalized)
            })
            .collect()
    }
}

#[derive(Deserialize)]
pub struct SearchDto {
    #[serde(default)]
    pub content: Vec<SearchBook>,
    #[serde(default = "default_true")]
    pub last: bool,
}

const fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
pub struct SearchBook {
    pub series_id: String,
    pub title: String,
    pub source_id: Option<String>,
    pub cover_image_id: Option<String>,
}

impl SearchBook {
    pub fn to_smanga(
        &self,
        api_url: &str,
        show_source: bool,
        sources: &HashMap<String, String>,
        clean_title: bool,
    ) -> SManga {
        let title = format_list_title(
            &self.title,
            self.source_id.as_deref(),
            show_source,
            sources,
            clean_title,
        );
        SManga {
            url: self.series_id.clone(),
            title: Some(title),
            thumbnail_url: self
                .cover_image_id
                .as_ref()
                .map(|id| format!("{api_url}/image/{id}")),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
        }
    }
}

#[derive(Deserialize)]
pub struct StaffSearchDto {
    #[serde(default)]
    pub content: Vec<StaffItem>,
}

#[derive(Deserialize)]
pub struct StaffItem {
    pub staff_id: String,
    pub name: String,
    pub native_name: Option<String>,
    #[serde(default)]
    pub alternate_names: Vec<String>,
}

#[derive(Deserialize)]
pub struct GroupSearchDto {
    #[serde(default)]
    pub items: Vec<GroupItem>,
}

#[derive(Deserialize)]
pub struct GroupItem {
    pub group_id: String,
    pub title: String,
}

#[derive(Deserialize)]
pub struct DetailsDto {
    pub title: String,
    pub slug: Option<String>,
    pub description: Option<String>,
    pub upload_status: String,
    pub format: Option<String>,
    pub source_id: Option<String>,
    #[serde(default)]
    pub series_staff: Vec<SeriesStaff>,
    #[serde(default)]
    pub genres: Vec<DetailsGenre>,
    #[serde(default)]
    pub series_alternate_titles: Vec<AlternateTitle>,
    pub edition_info: Option<String>,
    pub tracker_id: Option<String>,
    #[serde(default)]
    pub series_links: Vec<SeriesLink>,
    pub average_rating: Option<f64>,
    pub total_ratings: Option<i64>,
    #[serde(default)]
    pub series_covers: Vec<SeriesCover>,
    pub age_rating: Option<String>,
    pub is_pornographic: Option<bool>,
    pub is_disturbing: Option<bool>,
    pub original_language: Option<String>,
    pub translated_language: Option<String>,
    pub start_year: Option<i64>,
    pub end_year: Option<i64>,
    pub current_volumes: Option<i64>,
    pub total_views: Option<i64>,
    pub subscriber_count: Option<i64>,
}

#[derive(Deserialize)]
pub struct SeriesStaff {
    pub staff_id: String,
    pub name: String,
    pub native_name: Option<String>,
    pub role: String,
    #[serde(default)]
    pub priority: i32,
}

#[derive(Deserialize)]
pub struct DetailsGenre {
    pub genre_name: String,
}

#[derive(Deserialize)]
pub struct AlternateTitle {
    pub title: String,
}

#[derive(Deserialize)]
pub struct SeriesCover {
    pub image_id: String,
}

#[derive(Deserialize)]
pub struct SeriesLink {
    pub url: String,
    pub label: Option<String>,
    pub kind: Option<String>,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors upstream Kagane DetailsDto.toSManga display flags"
)]
pub struct DetailsRenderOpts<'a> {
    pub api_url: &'a str,
    pub source_name: Option<&'a str>,
    pub base_url: &'a str,
    pub show_edition: bool,
    pub show_source: bool,
    pub show_details: bool,
    pub clean_title: bool,
}

impl DetailsDto {
    pub fn to_smanga(&self, opts: &DetailsRenderOpts<'_>) -> SManga {
        let base = self.title.trim();
        let with_edition = match (&self.edition_info, opts.show_edition) {
            (Some(ed), true) if !ed.trim().is_empty() => format!("{base} ({ed})"),
            _ => base.to_owned(),
        };
        let title = match (opts.show_source, opts.source_name) {
            (true, Some(src)) => format!("{with_edition} [{src}]"),
            _ => clean_title_str(&with_edition, opts.clean_title),
        };
        let thumbnail_url = self
            .series_covers
            .first()
            .map(|c| format!("{}/image/{}", opts.api_url, c.image_id));

        let author = join_staff(&self.series_staff, is_creator_role);
        let artist = join_staff(&self.series_staff, is_artist_role);
        let genre = self
            .genres
            .iter()
            .map(|g| g.genre_name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let description = self.build_description(opts);

        SManga {
            url: String::new(),
            title: Some(title),
            thumbnail_url,
            artist: Some(artist),
            author: Some(author),
            description: Some(description),
            genre: Some(genre),
            status: parse_status(&self.upload_status),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
        }
    }

    fn build_description(&self, opts: &DetailsRenderOpts<'_>) -> String {
        let mut sections: Vec<String> = Vec::new();
        if let Some(raw) = &self.description {
            let text = html_whole_text(raw);
            if !text.trim().is_empty() {
                sections.push(text.trim().to_owned());
            }
        }

        let mut meta_lines = Vec::new();
        if opts.show_details
            && let Some(avg) = self.average_rating
            && let Some(line) = format_rating(avg / 10.0, self.total_ratings)
        {
            meta_lines.push(line);
        }

        let mut fields = Vec::new();
        if opts.show_details {
            self.collect_detail_fields(&mut fields);
        }
        self.collect_staff_fields(&mut fields);
        if !fields.is_empty() {
            meta_lines.push(fields.join(" · "));
        }
        if !meta_lines.is_empty() {
            sections.push(meta_lines.join("\n"));
        }

        if let (Some(name), Some(id)) = (opts.source_name, &self.source_id) {
            let link = format!("- [{name}]({}/sources/{id})", opts.base_url);
            sections.push(format!("**Source:**\n{link}"));
        }

        if opts.show_details {
            push_links_section(&mut sections, "Official Link(s)", &self.series_links, |k| {
                k == Some("Official")
            });
            push_links_section(&mut sections, "Tracker(s)", &self.series_links, |k| {
                k == Some("Tracker")
            });
            push_links_section(&mut sections, "Other(s)", &self.series_links, |k| {
                k.is_some_and(|v| v != "Official" && v != "Tracker")
            });
        }

        let alt: Vec<String> = self
            .series_alternate_titles
            .iter()
            .map(|a| a.title.trim())
            .filter(|s| !s.is_empty())
            .map(|s| format!("- {s}"))
            .collect();
        if !alt.is_empty() {
            sections.push(format!("**Associated Name(s):**\n{}", alt.join("\n")));
        }

        sections.join("\n\n")
    }

    fn collect_detail_fields(&self, fields: &mut Vec<String>) {
        let original_name = self.original_language.as_deref().and_then(language_name);
        if let Some(age) = &self.age_rating {
            let val = format_content_rating(age, self.is_pornographic, self.is_disturbing);
            push_field(fields, "Content Rating", &val);
        }
        if let Some(sub) = self.subscriber_count.filter(|&v| v > 0) {
            push_field(fields, "Followers", &compact_count(sub));
        }
        if let Some(fmt) = &self.format {
            push_field(fields, "Format", fmt);
        }
        if let Some(orig) = original_name {
            push_field(fields, "Original Language", orig);
        }
        if let Some(trans) = self
            .translated_language
            .as_deref()
            .and_then(language_name)
            .filter(|&name| Some(name) != original_name)
        {
            push_field(fields, "Translated Language", trans);
        }
        if let Some(views) = self.total_views.filter(|&v| v > 0) {
            push_field(fields, "Views", &compact_count(views));
        }
        if let Some(vols) = self.current_volumes.filter(|&v| v > 0) {
            push_field(fields, "Volumes", &vols.to_string());
        }
        if let Some(start) = self.start_year.filter(|&v| v > 0) {
            let year = match self.end_year.filter(|&end| end > start) {
                Some(end) => format!("{start}–{end}"),
                None => start.to_string(),
            };
            push_field(fields, "Year", &year);
        }
    }

    fn collect_staff_fields(&self, fields: &mut Vec<String>) {
        let mut other: Vec<&SeriesStaff> = self
            .series_staff
            .iter()
            .filter(|s| !is_creator_role(&s.role) && !is_artist_role(&s.role))
            .collect();
        other.sort_by_key(|s| s.priority);
        let mut order: Vec<&str> = Vec::new();
        let mut grouped: HashMap<&str, Vec<String>> = HashMap::new();
        for member in other {
            let display = match &member.native_name {
                Some(native) if !native.trim().is_empty() && native != &member.name => {
                    format!("{} ({native})", member.name)
                }
                _ => member.name.clone(),
            };
            if !grouped.contains_key(member.role.as_str()) {
                order.push(&member.role);
            }
            grouped.entry(&member.role).or_default().push(display);
        }
        for role in order {
            if let Some(names) = grouped.get(role) {
                push_field(fields, role, &names.join(", "));
            }
        }
    }
}

#[derive(Deserialize)]
pub struct BookIndexDto {
    count: usize,
    fields: Vec<String>,
    groups: Vec<ChapterGroup>,
    books: Vec<Vec<Value>>,
}

#[derive(Clone, Deserialize)]
pub struct ChapterGroup {
    pub title: String,
}

pub struct ChapterBook {
    pub id: String,
    pub title: String,
    pub date_upload: i64,
    pub number: f32,
    pub chapter_no: Option<String>,
    pub volume_no: Option<String>,
    pub groups: Vec<ChapterGroup>,
}

impl BookIndexDto {
    pub fn to_books(&self) -> Result<Vec<ChapterBook>, SourceError> {
        if self.books.len() != self.count {
            return Err(SourceError::Other(
                "Incomplete Kagane chapter index".to_owned(),
            ));
        }
        let field_idx: HashMap<&str, usize> = self
            .fields
            .iter()
            .enumerate()
            .map(|(i, f)| (f.as_str(), i))
            .collect();
        let mut out = Vec::with_capacity(self.books.len());
        for row in &self.books {
            let get = |name: &str| -> Result<&Value, SourceError> {
                field_idx
                    .get(name)
                    .and_then(|&i| row.get(i))
                    .ok_or_else(|| SourceError::Other(format!("missing field {name}")))
            };
            let id = get("book_id")?
                .as_str()
                .ok_or_else(|| SourceError::Other("invalid book_id".to_owned()))?
                .to_owned();
            let title = get("title")?
                .as_str()
                .ok_or_else(|| SourceError::Other("invalid title".to_owned()))?
                .to_owned();
            let date_upload = get("released_at")?
                .as_i64()
                .map_or(0, |secs| secs.saturating_mul(1000));
            #[expect(
                clippy::cast_possible_truncation,
                reason = "sort_no is f32 in upstream ChapterDto"
            )]
            let number = get("sort_no")?
                .as_f64()
                .ok_or_else(|| SourceError::Other("invalid sort_no".to_owned()))?
                as f32;
            let chapter_no = get("chapter_no")?.as_str().map(str::to_owned);
            let volume_no = get("volume_no")?.as_str().map(str::to_owned);
            let groups = get("group_ix")?.as_array().map_or_default(|arr| {
                arr.iter()
                    .filter_map(Value::as_u64)
                    .filter_map(|i| usize::try_from(i).ok())
                    .filter_map(|i| self.groups.get(i).cloned())
                    .collect()
            });
            out.push(ChapterBook {
                id,
                title,
                date_upload,
                number,
                chapter_no,
                volume_no,
                groups,
            });
        }
        Ok(out)
    }
}

impl ChapterBook {
    pub fn to_schapter(
        &self,
        series_id: &str,
        slug: Option<&str>,
        use_source_chapter_number: bool,
        chapter_title_mode: &str,
    ) -> SChapter {
        let mut memo = Map::new();
        if let Some(s) = slug.filter(|s| !s.trim().is_empty()) {
            memo.insert("seriesSlug".to_owned(), Value::from(s));
        }
        let mut scanlator = self
            .groups
            .iter()
            .map(|g| g.title.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let cleaned = METADATA_REGEX.replace(self.title.trim(), "");
        if let Some(caps) = CHAPTER_GROUP_REGEX.captures(&cleaned)
            && let Some(tag) = caps.get(1).or_else(|| caps.get(2))
        {
            scanlator.push_str(" (");
            scanlator.push_str(tag.as_str());
            scanlator.push(')');
        }
        SChapter {
            url: format!("/series/{series_id}/reader/{}", self.id),
            name: self.build_chapter_name(chapter_title_mode),
            chapter_number: if use_source_chapter_number {
                self.number
            } else {
                -1.0
            },
            scanlator: Some(scanlator),
            date_upload: self.date_upload,
            memo,
        }
    }

    fn build_chapter_name(&self, mode: &str) -> String {
        let trimmed = self.title.trim();
        let ch = self.chapter_no.as_deref().filter(|s| !s.trim().is_empty());
        let vol = self.volume_no.as_deref().filter(|s| !s.trim().is_empty());
        match mode {
            "optional" => {
                if trimmed.is_empty() && ch.is_none() && vol.is_some() {
                    self.build_chapter_name("vol_chapter")
                } else if trimmed.is_empty()
                    && let Some(c) = ch
                {
                    format!("Ch.{c}")
                } else {
                    trimmed.to_owned()
                }
            }
            "always" => {
                if ch.is_none() && vol.is_some() {
                    self.build_chapter_name("vol_chapter")
                } else if trimmed.is_empty() {
                    format!("Ch.{}", self.chapter_no.as_deref().unwrap_or("null"))
                } else {
                    format!(
                        "Ch.{} {trimmed}",
                        self.chapter_no.as_deref().unwrap_or("null")
                    )
                }
            }
            "vol_chapter" | "vol_local" => {
                let vol_part = vol.map_or_else(String::new, |v| format!("Vol.{v} "));
                let ch_part = ch.map_or_else(String::new, |c| format!("Ch.{c}"));
                let num_part = format!("{vol_part}{ch_part}").trim().to_owned();
                if num_part.is_empty() {
                    trimmed.to_owned()
                } else if trimmed.is_empty() || mode == "vol_local" {
                    num_part
                } else {
                    format!("{num_part} {trimmed}")
                }
            }
            _ => trimmed.to_owned(),
        }
    }
}

#[derive(Deserialize)]
pub struct ChallengeDto {
    pub access_token: String,
    pub cache_url: String,
    pub manifest: Option<ManifestDto>,
}

#[derive(Deserialize)]
pub struct ManifestDto {
    #[serde(default)]
    pub pages: Vec<PageDto>,
}

#[derive(Deserialize)]
pub struct PageDto {
    pub page_no: i32,
    pub page_id: String,
    pub ext: Option<String>,
}

#[derive(Deserialize)]
pub struct IntegrityDto {
    pub token: String,
    pub exp: i64,
}

fn format_list_title(
    title: &str,
    source_id: Option<&str>,
    show_source: bool,
    sources: &HashMap<String, String>,
    clean_title: bool,
) -> String {
    if show_source && !sources.is_empty() {
        let src = source_id
            .and_then(|id| sources.get(id))
            .map_or("null", String::as_str);
        format!("{} [{src}]", title.trim())
    } else {
        clean_title_str(title, clean_title)
    }
}

fn clean_title_str(input: &str, remove_extras: bool) -> String {
    if remove_extras {
        BRACKET_REGEX.replace(input, "").trim().to_owned()
    } else {
        input.trim().to_owned()
    }
}

fn is_creator_role(role: &str) -> bool {
    matches!(
        role.trim().to_lowercase().as_str(),
        "author" | "story" | "original creator"
    )
}

fn is_artist_role(role: &str) -> bool {
    matches!(role.trim().to_lowercase().as_str(), "artist" | "art")
}

fn join_staff(staff: &[SeriesStaff], pred: fn(&str) -> bool) -> String {
    let mut filtered: Vec<&SeriesStaff> = staff.iter().filter(|s| pred(&s.role)).collect();
    filtered.sort_by_key(|s| s.priority);
    let mut seen = HashSet::new();
    let mut names = Vec::new();
    for s in filtered {
        if seen.insert(s.staff_id.as_str()) {
            names.push(s.name.as_str());
        }
    }
    names.join(", ")
}

fn parse_status(status: &str) -> i32 {
    match status.to_uppercase().as_str() {
        "ONGOING" => 1,
        "COMPLETED" => 2,
        "HIATUS" => 6,
        "ABANDONED" => 5,
        _ => 0,
    }
}

fn language_name(code: &str) -> Option<&'static str> {
    match code {
        "en" => Some("English"),
        "ja" => Some("Japanese"),
        "ko" => Some("Korean"),
        "zh" => Some("Chinese"),
        "es" => Some("Spanish"),
        "es-419" => Some("Latin American Spanish"),
        "fr" => Some("French"),
        "de" => Some("German"),
        "pt" => Some("Portuguese"),
        "pt-BR" => Some("Brazilian Portuguese"),
        "ru" => Some("Russian"),
        "it" => Some("Italian"),
        "id" => Some("Indonesian"),
        "vi" => Some("Vietnamese"),
        "th" => Some("Thai"),
        "pl" => Some("Polish"),
        "hi" => Some("Hindi"),
        "ar" => Some("Arabic"),
        _ => None,
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "compact count formatting intentionally uses f64 division"
)]
fn compact_count(n: i64) -> String {
    let fmt = |div: f64, suffix: &str| {
        let s = format!("{:.1}", (n as f64) / div);
        format!("{}{suffix}", s.strip_suffix(".0").unwrap_or(&s))
    };
    if n >= 1_000_000_000 {
        fmt(1_000_000_000.0, "B")
    } else if n >= 1_000_000 {
        fmt(1_000_000.0, "M")
    } else if n >= 1_000 {
        fmt(1_000.0, "K")
    } else {
        n.to_string()
    }
}

fn format_content_rating(
    rating: &str,
    is_pornographic: Option<bool>,
    is_disturbing: Option<bool>,
) -> String {
    let base = match rating {
        "Safe" => "Safe".to_owned(),
        "FifteenPlus" => "Fifteen Plus".to_owned(),
        "EighteenPlus" => "Eighteen Plus".to_owned(),
        other => {
            let mut out = String::new();
            for (i, ch) in other.chars().enumerate() {
                if i > 0 && ch.is_ascii_uppercase() {
                    out.push(' ');
                }
                out.push(ch);
            }
            out.trim().to_owned()
        }
    };
    let mut flags = Vec::new();
    if is_pornographic == Some(true) {
        flags.push("Pornographic");
    }
    if is_disturbing == Some(true) {
        flags.push("Disturbing");
    }
    if flags.is_empty() {
        base
    } else {
        format!("{base} ({})", flags.join(", "))
    }
}

fn format_rating(score: f64, votes: Option<i64>) -> Option<String> {
    if !score.is_finite() || score <= 0.0 {
        return None;
    }
    let clamped = score.clamp(0.0, 10.0);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 0.0..=10.0 so half-star steps are in 0..=10"
    )]
    let half_steps = clamped.round() as usize;
    let full = half_steps / 2;
    let half = half_steps % 2;
    let empty = 5usize.saturating_sub(full + half);
    let stars = format!(
        "{}{}{}",
        "★".repeat(full),
        "✬".repeat(half),
        "☆".repeat(empty)
    );
    let score_str = format!("{clamped:.2}");
    let score_str = score_str.trim_end_matches('0').trim_end_matches('.');
    match votes.filter(|&v| v > 0) {
        Some(v) => Some(format!("{stars} {score_str} ({v})")),
        None => Some(format!("{stars} {score_str}")),
    }
}

fn push_field(fields: &mut Vec<String>, label: &str, value: &str) {
    let trimmed = value.trim();
    if !trimmed.is_empty() {
        fields.push(format!("**{label}:** {trimmed}"));
    }
}

fn push_links_section(
    sections: &mut Vec<String>,
    label: &str,
    links: &[SeriesLink],
    pred: fn(Option<&str>) -> bool,
) {
    let items: Vec<String> = links
        .iter()
        .filter(|l| pred(l.kind.as_deref()))
        .map(|l| {
            let text = l.label.as_deref().unwrap_or(&l.url);
            let url = l.url.replace('(', "%28").replace(')', "%29");
            format!("- [{text}]({url})")
        })
        .collect();
    if !items.is_empty() {
        sections.push(format!("**{label}:**\n{}", items.join("\n")));
    }
}

fn html_whole_text(raw: &str) -> String {
    let replaced = raw.trim().replace("\r\n", "\u{E000}").replace('\n', "<br>");
    let fragment = Html::parse_fragment(&replaced);
    let mut out = String::new();
    for node in fragment.tree.nodes() {
        match node.value() {
            Node::Text(text) => out.push_str(text),
            Node::Element(el) if el.name().eq_ignore_ascii_case("br") => out.push('\n'),
            _ => {}
        }
    }
    out.replace('\u{E000}', "\r\n")
}
