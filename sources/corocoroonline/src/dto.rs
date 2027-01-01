use crate::proto::{self, Fields};

pub(crate) struct Ranking {
    pub tag_id: String,
    pub tag_type: String,
    pub titles: Option<Vec<Title>>,
    pub chapters: Option<Vec<Title>>,
}

#[derive(Clone)]
pub(crate) struct Title {
    pub id: i64,
    pub name: String,
    pub thumbnail: Option<String>,
}

fn title(fields: &Fields<'_>) -> Option<Title> {
    Some(Title {
        id: proto::int(fields, 1)?,
        name: proto::string(fields, 3)?.to_owned(),
        thumbnail: proto::message(fields, 5)
            .and_then(|image| proto::string(&image, 1).map(str::to_owned)),
    })
}

pub(crate) fn rankings(fields: &Fields<'_>) -> Vec<Ranking> {
    proto::messages(fields, 2)
        .iter()
        .map(|ranking| {
            let tag = proto::message(ranking, 1);
            Ranking {
                tag_id: tag
                    .as_ref()
                    .and_then(|tag| proto::string(tag, 1))
                    .unwrap_or_default()
                    .to_owned(),
                tag_type: tag
                    .as_ref()
                    .and_then(|tag| proto::string(tag, 2))
                    .unwrap_or_default()
                    .to_owned(),
                titles: proto::message(ranking, 2).map(|titles| {
                    proto::messages(&titles, 1)
                        .iter()
                        .filter_map(title)
                        .collect()
                }),
                chapters: proto::message(ranking, 3).map(|chapters| {
                    proto::messages(&chapters, 1)
                        .iter()
                        .filter_map(|chapter| proto::message(chapter, 2))
                        .filter_map(|entry| title(&entry))
                        .collect()
                }),
            }
        })
        .collect()
}

impl Ranking {
    pub(crate) fn manga_list(&self) -> Vec<Title> {
        if let Some(titles) = &self.titles {
            return titles.clone();
        }
        let Some(chapters) = &self.chapters else {
            return Vec::new();
        };
        let mut seen: Vec<i64> = Vec::new();
        chapters
            .iter()
            .filter(|title| {
                if seen.contains(&title.id) {
                    return false;
                }
                seen.push(title.id);
                true
            })
            .cloned()
            .collect()
    }
}

pub(crate) fn latest_titles(fields: &Fields<'_>) -> Vec<Title> {
    let Some(list) = proto::message(fields, 1) else {
        return Vec::new();
    };
    proto::messages(&list, 2).iter().filter_map(title).collect()
}

pub(crate) struct Details {
    pub title: Option<Title>,
    pub authors: Option<Vec<String>>,
    pub description: Option<String>,
    pub chapters: Vec<Chapter>,
}

pub(crate) struct Chapter {
    pub id: i64,
    pub name: String,
    pub points: Option<Points>,
    pub start_epoch: i64,
}

pub(crate) struct Points {
    pub point: Option<i64>,
}

pub(crate) fn details(fields: &Fields<'_>) -> Details {
    let has_authors = proto::bytes(fields, 3).is_some();
    Details {
        title: proto::message(fields, 2).and_then(|entry| title(&entry)),
        authors: has_authors.then(|| {
            proto::messages(fields, 3)
                .iter()
                .filter_map(|author| proto::string(author, 2).map(str::to_owned))
                .collect()
        }),
        description: proto::string(fields, 6).map(str::to_owned),
        chapters: proto::messages(fields, 8)
            .iter()
            .filter_map(|chapter| {
                Some(Chapter {
                    id: proto::int(chapter, 1)?,
                    name: proto::string(chapter, 2)?.to_owned(),
                    points: proto::message(chapter, 5).map(|points| Points {
                        point: proto::int(&points, 2),
                    }),
                    start_epoch: proto::int(chapter, 9).unwrap_or_default(),
                })
            })
            .collect(),
    }
}

pub(crate) struct Viewer {
    pub pages: Vec<String>,
    pub key: String,
    pub iv: String,
}

pub(crate) fn viewer(fields: &Fields<'_>) -> Viewer {
    Viewer {
        pages: proto::messages(fields, 2)
            .iter()
            .filter_map(|page| proto::string(page, 1).map(str::to_owned))
            .collect(),
        key: proto::string(fields, 19).unwrap_or_default().to_owned(),
        iv: proto::string(fields, 20).unwrap_or_default().to_owned(),
    }
}
