use serde::Deserialize;

use ext_common::api::SManga;

use crate::markdown::MarkdownDescription;

#[derive(Deserialize)]
pub(crate) struct Response<T> {
    pub code: i64,
    pub message: String,
    pub results: T,
}

#[derive(Deserialize)]
pub(crate) struct ComicList {
    list: Vec<Comic>,
    total: i64,
    offset: i64,
}

impl ComicList {
    pub(crate) fn to_mangas_page(&self) -> (Vec<SManga>, bool) {
        let mangas = self.list.iter().map(Comic::to_smanga).collect();
        (
            mangas,
            self.offset + i64::try_from(self.list.len()).unwrap_or(0) < self.total,
        )
    }
}

#[derive(Deserialize)]
pub(crate) struct Comic {
    name: String,
    #[serde(rename = "path_word")]
    path_word: String,
    cover: Option<String>,
    alias: Option<String>,
    #[serde(default)]
    author: Vec<Tag>,
    #[serde(default)]
    theme: Vec<Tag>,
    #[serde(default)]
    females: Vec<Tag>,
    #[serde(default)]
    males: Vec<Tag>,
    brief: Option<String>,
    status: Option<ValueTag>,
    region: Option<ValueTag>,
    restrict: Option<ValueTag>,
}

#[derive(Deserialize)]
struct Tag {
    name: String,
}

#[derive(Deserialize)]
struct ValueTag {
    value: i64,
    display: String,
}

impl Comic {
    pub(crate) fn to_smanga(&self) -> SManga {
        SManga {
            url: self.path_word.clone(),
            title: Some(self.name.clone()),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            thumbnail_url: self.cover.clone(),
            update_strategy: ext_common::api::UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }

    pub(crate) fn to_smanga_details(&self) -> SManga {
        let mut manga = self.to_smanga();
        let author = join_names(&self.author);
        manga.author = (!author.is_empty()).then_some(author);
        let terms: Vec<&Tag> = self
            .theme
            .iter()
            .chain(self.females.iter())
            .chain(self.males.iter())
            .collect();
        let genre = join_tags(&terms);
        manga.genre = (!genre.is_empty()).then_some(genre);
        manga.status = match self.status.as_ref().map(|status| status.value) {
            Some(0) => 1,
            Some(1) => 2,
            _ => 0,
        };
        let mut description = MarkdownDescription::default();
        description.info(&[
            self.region.as_ref().map(|region| region.display.as_str()),
            self.restrict
                .as_ref()
                .map(|restrict| restrict.display.as_str()),
        ]);
        description.description(self.brief.as_deref());
        let aliases: Vec<String> = self
            .alias
            .as_deref()
            .unwrap_or_default()
            .split(',')
            .map(|alias| alias.trim().to_owned())
            .filter(|alias| !alias.is_empty() && *alias != self.name)
            .collect();
        description.alt_titles(&aliases, "別名");
        manga.alt_titles = aliases;
        manga.genres = manga.effective_genres();
        manga.original_language = self
            .region
            .as_ref()
            .and_then(|r| match r.display.as_str() {
                "日本" => Some("ja"),
                "韓國" | "韩国" => Some("ko"),
                "中國" | "中国" => Some("zh"),
                _ => None,
            })
            .map(str::to_owned);
        manga.description = description.build();
        manga
    }
}

fn join_names(tags: &[Tag]) -> String {
    tags.iter()
        .map(|tag| tag.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn join_tags(tags: &[&Tag]) -> String {
    tags.iter()
        .map(|tag| tag.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

#[derive(Deserialize)]
pub(crate) struct ComicDetails {
    pub comic: Comic,
    pub groups: OrderedGroups,
}

#[derive(Default)]
pub(crate) struct OrderedGroups(pub Vec<(String, Group)>);

impl OrderedGroups {
    pub(crate) fn iter(&self) -> std::slice::Iter<'_, (String, Group)> {
        self.0.iter()
    }
}

impl<'de> Deserialize<'de> for OrderedGroups {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct GroupsVisitor;

        impl<'de> serde::de::Visitor<'de> for GroupsVisitor {
            type Value = OrderedGroups;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a map of chapter groups")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let mut groups = Vec::new();
                while let Some((key, group)) = map.next_entry::<String, Group>()? {
                    groups.push((key, group));
                }
                Ok(OrderedGroups(groups))
            }
        }

        deserializer.deserialize_map(GroupsVisitor)
    }
}

#[derive(Deserialize)]
pub(crate) struct Group {
    #[serde(rename = "path_word")]
    pub path_word: String,
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct ChapterList {
    pub list: Vec<Chapter>,
    pub total: i64,
}

#[derive(Deserialize)]
pub(crate) struct Chapter {
    uuid: String,
    name: String,
    #[serde(rename = "comic_path_word")]
    comic_path_word: String,
    #[serde(rename = "datetime_created")]
    datetime_created: Option<String>,
}

impl Chapter {
    pub(crate) fn to_schapter(&self, group: &Group) -> ext_common::api::SChapter {
        let name = if group.path_word == "default" {
            self.name.clone()
        } else {
            format!("{}：{}", group.name, self.name)
        };
        ext_common::api::SChapter {
            url: format!("{}/{}", self.comic_path_word, self.uuid),
            name,
            chapter_number: -1.0,
            scanlator: None,
            date_upload: crate::dates::parse_date(self.datetime_created.as_deref()),
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterResult {
    #[serde(rename = "is_lock")]
    pub is_lock: bool,
    pub chapter: ChapterContents,
}

#[derive(Deserialize)]
pub(crate) struct ChapterContents {
    pub contents: Vec<Image>,
}

#[derive(Deserialize)]
pub(crate) struct Image {
    pub url: String,
}
