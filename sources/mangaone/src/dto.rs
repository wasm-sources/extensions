use crate::proto::{self, Fields};

pub(crate) struct Entry {
    pub id: i64,
    pub name: String,
    pub cover: Option<String>,
}

pub(crate) fn ranking_entry(entry: &Fields<'_>) -> Option<Entry> {
    Some(Entry {
        id: proto::int(entry, 1)?,
        name: proto::string(entry, 2)?.to_owned(),
        cover: proto::string(entry, 6).map(str::to_owned),
    })
}

pub(crate) fn latest_entry(entry: &Fields<'_>) -> Option<Entry> {
    Some(Entry {
        id: proto::int(entry, 1)?,
        name: proto::string(entry, 2)?.to_owned(),
        cover: proto::string(entry, 16)
            .or_else(|| proto::string(entry, 6))
            .map(str::to_owned),
    })
}

pub(crate) fn ranking_lists<'a>(fields: &Fields<'a>) -> Vec<Fields<'a>> {
    proto::messages(fields, 1)
        .iter()
        .flat_map(|category| proto::messages(category, 3))
        .collect()
}

pub(crate) fn ranking_titles(list: &Fields<'_>) -> Vec<Entry> {
    proto::messages(list, 3)
        .iter()
        .filter_map(|title| proto::message(title, 1))
        .filter_map(|entry| ranking_entry(&entry))
        .collect()
}

pub(crate) fn response_list_titles(list: &Fields<'_>) -> Vec<Entry> {
    proto::messages(list, 3)
        .iter()
        .filter_map(|wrapper| proto::message(wrapper, 1))
        .filter_map(|titles| proto::message(&titles, 1))
        .filter_map(|entry| latest_entry(&entry))
        .collect()
}

pub(crate) struct Details {
    pub name: String,
    pub info_text: Option<String>,
    pub authors: Option<String>,
    pub thumbnail: Option<String>,
}

pub(crate) fn details(fields: &Fields<'_>) -> Option<Details> {
    let detail_entry = proto::message(fields, 5)?;
    let details = proto::message(&detail_entry, 1)?;
    Some(Details {
        name: proto::string(&details, 2)?.to_owned(),
        info_text: proto::string(&details, 4).map(str::to_owned),
        authors: proto::string(&details, 5).map(str::to_owned),
        thumbnail: proto::message(&details, 22)
            .and_then(|thumbnail| proto::string(&thumbnail, 3).map(str::to_owned)),
    })
}

pub(crate) struct Chapters {
    pub id: i64,
    pub title: String,
    pub sub_name: Option<String>,
    pub date: Option<String>,
    pub points: Option<Points>,
}

pub(crate) struct Points {
    pub shortage: Option<i64>,
    pub life: Option<i64>,
    pub coin: Option<i64>,
}

impl Points {
    pub(crate) fn is_locked(&self) -> bool {
        self.shortage.is_some() || self.life.is_some() || self.coin.is_some()
    }
}

pub(crate) fn chapters(fields: &Fields<'_>) -> Vec<Chapters> {
    let Some(list) = proto::message(fields, 1) else {
        return Vec::new();
    };
    proto::messages(&list, 1)
        .iter()
        .filter_map(|chapter| {
            Some(Chapters {
                id: proto::int(chapter, 1)?,
                title: proto::string(chapter, 2)?.to_owned(),
                sub_name: proto::string(chapter, 3)
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned),
                date: proto::string(chapter, 5).map(str::to_owned),
                points: proto::message(chapter, 16).map(|points| Points {
                    shortage: proto::int(&points, 1),
                    life: proto::int(&points, 2),
                    coin: proto::int(&points, 3),
                }),
            })
        })
        .collect()
}

pub(crate) struct Viewer {
    pub pages: Vec<String>,
    pub key: String,
    pub iv: String,
}

pub(crate) fn viewer(fields: &Fields<'_>) -> Viewer {
    Viewer {
        pages: proto::messages(fields, 1)
            .iter()
            .filter_map(|image| proto::message(image, 1))
            .filter_map(|page| proto::string(&page, 1).map(str::to_owned))
            .collect(),
        key: proto::string(fields, 3).unwrap_or_default().to_owned(),
        iv: proto::string(fields, 4).unwrap_or_default().to_owned(),
    }
}
