use ext_common::api::{ChapterThumbnail, SChapter, SManga, UpdateStrategy};

use crate::proto::Message;

pub(crate) const LANGUAGE_ENGLISH: i32 = 0;
pub(crate) const LANGUAGE_SPANISH: i32 = 1;
pub(crate) const LANGUAGE_FRENCH: i32 = 2;
pub(crate) const LANGUAGE_INDONESIAN: i32 = 3;
pub(crate) const LANGUAGE_PORTUGUESE_BR: i32 = 4;
pub(crate) const LANGUAGE_RUSSIAN: i32 = 5;
pub(crate) const LANGUAGE_THAI: i32 = 6;
pub(crate) const LANGUAGE_GERMAN: i32 = 7;
pub(crate) const LANGUAGE_VIETNAMESE: i32 = 9;

const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;

const SCHEDULE_COMPLETED: u64 = 8;
const SCHEDULE_ONE_SHOT: u64 = 9;
const SCHEDULE_HIATUS: u64 = 10;

const MAGAZINES: &[(i32, &str)] = &[
    (1, "Weekly Shounen Jump"),
    (2, "Jump SQ."),
    (3, "V Jump"),
    (4, "Weekly Young Jump"),
    (5, "Shounen Jump+"),
    (8, "MANGA Plus Creators"),
    (9, "Manga Mee"),
    (12, "Tonari no Young Jump"),
    (16, "Saikyou Jump"),
    (19, "Shounen Jump GIGA"),
    (20, "Ultra Jump"),
    (21, "Dash X Comic"),
    (23, "Bessatsu Margaret"),
    (24, "Young Jump+"),
];

pub(crate) struct ApiResponse {
    pub success: Option<Success>,
    pub error: Option<Error>,
}

pub(crate) struct Error {
    english_popup: Option<Popup>,
    spanish_popup: Option<Popup>,
}

pub(crate) struct Popup {
    pub subject: String,
    pub body: String,
}

pub(crate) struct Success {
    pub title_detail: Option<TitleDetail>,
    pub manga_viewer: Option<Viewer>,
    pub all_titles: Option<AllTitles>,
    pub all_titles_v3: Option<AllTitlesV3>,
    pub title_ranking: Option<TitleRanking>,
    pub web_home: Option<WebHome>,
}

pub(crate) struct AllTitles {
    pub groups: Vec<AllTitlesGroup>,
}

pub(crate) struct AllTitlesGroup {
    pub titles: Vec<Title>,
}

pub(crate) struct AllTitlesV3 {
    pub titles: Vec<AllTitlesEntry>,
}

pub(crate) struct AllTitlesEntry {
    pub title: Title,
}

pub(crate) struct TitleRanking {
    pub ranked: Vec<RankedTitle>,
}

pub(crate) struct RankedTitle {
    pub titles: Vec<Title>,
}

pub(crate) struct WebHome {
    pub groups: Vec<UpdatedGroup>,
    pub featured: Option<Featured>,
}

pub(crate) struct Featured {
    pub title: Option<UpdatedTitle>,
}

pub(crate) struct UpdatedGroup {
    pub titles: Vec<UpdatedTitle>,
}

pub(crate) struct UpdatedTitle {
    pub latest_chapters: Vec<LatestChapter>,
    pub updated_at: u64,
}

pub(crate) struct LatestChapter {
    pub title: Title,
}

pub(crate) struct Title {
    pub id: i32,
    pub name: String,
    pub author: Option<String>,
    pub portrait_image_url: String,
    pub language: i32,
}

pub(crate) struct TitleDetail {
    pub title: Title,
    pub overview: String,
    pub viewing_period_description: String,
    pub non_appearance_info: String,
    pub chapter_groups: Vec<ChapterGroup>,
    pub genre_list: Vec<TagName>,
    pub title_labels: Option<TitleLabels>,
    pub label_v2: Option<LabelV2>,
}

pub(crate) struct TitleLabels {
    pub release_schedule: u64,
}

pub(crate) struct LabelV2 {
    pub id: i32,
}

pub(crate) struct TagName {
    pub name: String,
}

pub(crate) struct ChapterGroup {
    pub first: Vec<Chapter>,
    pub last: Vec<Chapter>,
}

pub(crate) struct Chapter {
    pub id: i32,
    pub name: String,
    pub sub_title: Option<String>,
    pub thumbnail_url: Option<String>,
    pub start_timestamp: u64,
}

pub(crate) struct Viewer {
    pub pages: Vec<ViewerPage>,
    pub view_token: Option<String>,
}

pub(crate) struct ViewerPage {
    pub manga_page: Option<MangaPage>,
}

pub(crate) struct MangaPage {
    pub image_url: String,
    pub encryption_key: Option<String>,
}

fn int32(value: u64) -> Option<i32> {
    i32::try_from(value).ok()
}

fn text_or_empty(message: &Message<'_>, number: u32) -> String {
    message.text(number).unwrap_or_default()
}

pub(crate) fn decode(bytes: &[u8]) -> Option<ApiResponse> {
    let message = Message::parse(bytes)?;
    Some(ApiResponse {
        success: message.message(1).map(|message| decode_success(&message)),
        error: message.message(2).map(|message| decode_error(&message)),
    })
}

impl Error {
    pub(crate) fn lang_popup(&self, lang_code: i32) -> Option<&Popup> {
        if lang_code == LANGUAGE_SPANISH {
            self.spanish_popup.as_ref().or(self.english_popup.as_ref())
        } else {
            self.english_popup.as_ref()
        }
    }
}

fn decode_error(message: &Message<'_>) -> Error {
    Error {
        english_popup: message.message(2).map(|message| decode_popup(&message)),
        spanish_popup: message.message(3).map(|message| decode_popup(&message)),
    }
}

fn decode_popup(message: &Message<'_>) -> Popup {
    Popup {
        subject: text_or_empty(message, 1),
        body: text_or_empty(message, 2),
    }
}

fn decode_success(message: &Message<'_>) -> Success {
    Success {
        title_detail: message
            .message(8)
            .map(|message| decode_title_detail(&message)),
        manga_viewer: message.message(10).map(|message| decode_viewer(&message)),
        all_titles: message.message(25).map(|message| AllTitles {
            groups: message
                .messages(1)
                .into_iter()
                .map(|message| decode_all_titles_group(&message))
                .collect(),
        }),
        all_titles_v3: message.message(35).map(|message| AllTitlesV3 {
            titles: message
                .messages(3)
                .into_iter()
                .map(|message| decode_all_titles_entry(&message))
                .collect(),
        }),
        title_ranking: message.message(37).map(|message| TitleRanking {
            ranked: message
                .messages(3)
                .into_iter()
                .map(|message| RankedTitle {
                    titles: message
                        .messages(2)
                        .into_iter()
                        .map(|message| decode_title(&message))
                        .collect(),
                })
                .collect(),
        }),
        web_home: message.message(38).map(|message| decode_web_home(&message)),
    }
}

fn decode_all_titles_group(message: &Message<'_>) -> AllTitlesGroup {
    AllTitlesGroup {
        titles: message
            .messages(2)
            .into_iter()
            .map(|message| decode_title(&message))
            .collect(),
    }
}

fn decode_all_titles_entry(message: &Message<'_>) -> AllTitlesEntry {
    AllTitlesEntry {
        title: message
            .message(2)
            .map_or_else(Title::empty, |message| decode_title(&message)),
    }
}

fn decode_web_home(message: &Message<'_>) -> WebHome {
    WebHome {
        groups: message
            .messages(2)
            .into_iter()
            .map(|message| UpdatedGroup {
                titles: message
                    .messages(2)
                    .into_iter()
                    .map(|message| decode_updated_title(&message))
                    .collect(),
            })
            .collect(),
        featured: message.message(7).map(|message| Featured {
            title: message
                .message(2)
                .map(|message| decode_updated_title(&message)),
        }),
    }
}

fn decode_updated_title(message: &Message<'_>) -> UpdatedTitle {
    UpdatedTitle {
        latest_chapters: message
            .messages(3)
            .into_iter()
            .map(|message| LatestChapter {
                title: message
                    .message(1)
                    .map_or_else(Title::empty, |message| decode_title(&message)),
            })
            .collect(),
        updated_at: message.varint(6).unwrap_or_default(),
    }
}

fn decode_title(message: &Message<'_>) -> Title {
    Title {
        id: message.varint(1).and_then(int32).unwrap_or_default(),
        name: text_or_empty(message, 2),
        author: message.text(3),
        portrait_image_url: text_or_empty(message, 4),
        language: message
            .varint(7)
            .and_then(int32)
            .unwrap_or(LANGUAGE_ENGLISH),
    }
}

fn decode_title_detail(message: &Message<'_>) -> TitleDetail {
    TitleDetail {
        title: message
            .message(1)
            .map_or_else(Title::empty, |message| decode_title(&message)),
        overview: text_or_empty(message, 3),
        viewing_period_description: text_or_empty(message, 7),
        non_appearance_info: text_or_empty(message, 8),
        chapter_groups: message
            .messages(28)
            .into_iter()
            .map(|message| decode_chapter_group(&message))
            .collect(),
        genre_list: message
            .messages(31)
            .into_iter()
            .map(|message| decode_tag_name(&message))
            .collect(),
        title_labels: message.message(32).map(|message| TitleLabels {
            release_schedule: message.varint(1).unwrap_or_default(),
        }),
        label_v2: message.message(39).map(|message| LabelV2 {
            id: message.varint(1).and_then(int32).unwrap_or(-1),
        }),
    }
}

fn decode_tag_name(message: &Message<'_>) -> TagName {
    TagName {
        name: text_or_empty(message, 1),
    }
}

fn decode_chapter_group(message: &Message<'_>) -> ChapterGroup {
    ChapterGroup {
        first: message
            .messages(2)
            .into_iter()
            .map(|message| decode_chapter(&message))
            .collect(),
        last: message
            .messages(4)
            .into_iter()
            .map(|message| decode_chapter(&message))
            .collect(),
    }
}

fn decode_chapter(message: &Message<'_>) -> Chapter {
    Chapter {
        id: message.varint(2).and_then(int32).unwrap_or_default(),
        name: text_or_empty(message, 3),
        sub_title: message.text(4),
        thumbnail_url: message.text(5),
        start_timestamp: message.varint(6).unwrap_or_default(),
    }
}

fn decode_viewer(message: &Message<'_>) -> Viewer {
    Viewer {
        pages: message
            .messages(1)
            .into_iter()
            .map(|message| ViewerPage {
                manga_page: message.message(1).map(|page| MangaPage {
                    image_url: text_or_empty(&page, 1),
                    encryption_key: page.text(5),
                }),
            })
            .collect(),
        view_token: message.text(19),
    }
}

impl Title {
    fn empty() -> Self {
        Self {
            id: 0,
            name: String::new(),
            author: None,
            portrait_image_url: String::new(),
            language: LANGUAGE_ENGLISH,
        }
    }

    pub(crate) fn to_smanga(&self) -> SManga {
        let author = self
            .author
            .as_ref()
            .map(|author| author.replace(" / ", ", "));
        SManga {
            url: format!("#/titles/{}", self.id),
            title: Some(self.name.clone()),
            author: author.clone(),
            artist: author,
            thumbnail_url: (!self.portrait_image_url.is_empty())
                .then(|| self.portrait_image_url.clone()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }
}

impl TitleDetail {
    pub(crate) fn chapter_list(&self) -> impl Iterator<Item = &Chapter> {
        self.chapter_groups
            .iter()
            .flat_map(|group| group.first.iter().chain(group.last.iter()))
    }

    pub(crate) fn to_smanga(&self) -> SManga {
        let mut manga = self.title.to_smanga();
        manga.description = Some(
            [
                self.overview.as_str(),
                self.viewing_period_description.as_str(),
            ]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"),
        );
        let mut genre: Vec<&str> = self
            .genre_list
            .iter()
            .map(|tag| tag.name.as_str())
            .collect();
        if let Some(magazine) = self.magazine() {
            genre.push(magazine);
        }
        manga.genres = genre
            .into_iter()
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect();
        manga.status = self.status();
        manga
    }

    fn magazine(&self) -> Option<&'static str> {
        self.label_v2.as_ref().and_then(|label| {
            MAGAZINES
                .iter()
                .find(|(id, _)| *id == label.id)
                .map(|(_, name)| *name)
        })
    }

    fn status(&self) -> i32 {
        match self
            .title_labels
            .as_ref()
            .map(|labels| labels.release_schedule)
        {
            Some(SCHEDULE_COMPLETED | SCHEDULE_ONE_SHOT) => STATUS_COMPLETED,
            Some(SCHEDULE_HIATUS) => STATUS_ON_HIATUS,
            _ => {
                if is_hiatus_text(&self.non_appearance_info) {
                    STATUS_ON_HIATUS
                } else {
                    STATUS_ONGOING
                }
            }
        }
    }
}

fn is_hiatus_text(text: &str) -> bool {
    static HIATUS: std::sync::LazyLock<Option<regex::Regex>> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)on (a )?hiatus|suspendid|suspendu").ok()
    });
    HIATUS.as_ref().is_some_and(|regex| regex.is_match(text))
}

impl Chapter {
    pub(crate) fn is_expired(&self) -> bool {
        self.sub_title.is_none()
    }

    pub(crate) fn to_schapter(&self, subtitle_only: bool) -> SChapter {
        let name = match (&self.sub_title, subtitle_only) {
            (Some(sub_title), true) => sub_title.clone(),
            (sub_title, _) => format!(
                "{} - {}",
                self.name,
                sub_title.as_deref().unwrap_or_default()
            ),
        };
        SChapter {
            url: format!("#/viewer/{}", self.id),
            name,
            number: self
                .name
                .split_once('#')
                .and_then(|(_, v)| v.trim().parse().ok())
                .map(ext_common::metadata::chapter_number_string),
            chapter_number: chapter_number(&self.name),
            date_upload: timestamp_millis(self.start_timestamp),
            scanlators: vec!["MANGA Plus".to_owned()],
            thumbnail: self
                .thumbnail_url
                .as_deref()
                .and_then(|url| ChapterThumbnail::clamped(url, 450.0 / 250.0)),
            ..SChapter::default()
        }
    }
}

fn chapter_number(name: &str) -> f32 {
    let after = name.split_once('#').map_or("", |(_, after)| after);
    after.trim().parse::<f32>().unwrap_or(-1.0)
}

fn timestamp_millis(seconds: u64) -> i64 {
    i64::try_from(seconds)
        .unwrap_or(i64::MAX / 1000)
        .saturating_mul(1000)
}

#[cfg(test)]
mod tests {
    use super::{Chapter, chapter_number, is_hiatus_text};
    use crate::proto::Message;

    #[test]
    fn chapter_number_comes_after_the_hash() {
        assert!((chapter_number("#1201") - 1201.0).abs() < f32::EPSILON);
        assert!((chapter_number("#12.5") - 12.5).abs() < f32::EPSILON);
        assert!((chapter_number("#12.5 - extra") + 1.0).abs() < f32::EPSILON);
        assert!((chapter_number("no number") + 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn hiatus_words_from_the_non_appearance_text() {
        assert!(is_hiatus_text("The series is on hiatus."));
        assert!(is_hiatus_text("Temporarily suspendida"));
        assert!(!is_hiatus_text("Updated weekly"));
    }

    #[test]
    fn chapter_name_and_url() {
        let chapter = Chapter {
            id: 7,
            name: "#3".to_owned(),
            sub_title: Some("Chapter 3".to_owned()),
            thumbnail_url: None,
            start_timestamp: 1_600_000_000,
        };
        let free = chapter.to_schapter(false);
        assert_eq!(free.url, "#/viewer/7");
        assert_eq!(free.name, "#3 - Chapter 3");
        assert_eq!(free.scanlators, ["MANGA Plus"]);
        assert_eq!(free.date_upload, 1_600_000_000_000);
        let subtitle = chapter.to_schapter(true);
        assert_eq!(subtitle.name, "Chapter 3");
    }

    fn varint(mut value: u64) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let byte = u8::try_from(value & 0x7f).unwrap_or_default();
            value >>= 7;
            if value == 0 {
                out.push(byte);
                return out;
            }
            out.push(byte | 0x80);
        }
    }

    fn length_delimited(number: u32, body: &[u8]) -> Vec<u8> {
        let mut out = varint(u64::from(number) << 3 | 2);
        out.extend(varint(u64::try_from(body.len()).unwrap()));
        out.extend(body);
        out
    }

    fn field_varint(number: u32, value: u64) -> Vec<u8> {
        let mut out = varint(u64::from(number) << 3);
        out.extend(varint(value));
        out
    }

    #[test]
    fn decodes_a_title_from_protobuf() {
        let mut title = field_varint(1, 100_020);
        title.extend(length_delimited(2, b"One Piece"));
        title.extend(length_delimited(3, b"Eiichiro Oda"));
        title.extend(length_delimited(4, b"https://img/1.webp"));
        title.extend(field_varint(7, 7));
        let bytes = length_delimited(8, &length_delimited(1, &title));
        let message = Message::parse(&bytes).unwrap();
        let detail = super::decode_title_detail(&message.message(8).unwrap());
        assert_eq!(detail.title.name, "One Piece");
        assert_eq!(detail.title.language, 7);
        let manga = detail.to_smanga();
        assert_eq!(manga.url, "#/titles/100020");
        assert_eq!(manga.author.as_deref(), Some("Eiichiro Oda"));
    }
}
