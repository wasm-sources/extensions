use std::collections::HashSet;

use ext_common::api::{SChapter, SManga};

#[derive(serde::Deserialize)]
pub(crate) struct RankingResponse {
    titles: Option<Vec<RankingTitle>>,
}

impl RankingResponse {
    pub(crate) fn into_mangas(self) -> Vec<SManga> {
        self.titles
            .unwrap_or_default()
            .into_iter()
            .map(RankingTitle::into_manga)
            .collect()
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RankingTitle {
    id: i64,
    name: String,
    thumbnail_path: Option<String>,
}

impl RankingTitle {
    fn into_manga(self) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.name),
            thumbnail_url: self.thumbnail_path,
            ..SManga::default()
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterListResponse {
    packages: Vec<ChapterPackage>,
    user_packages: Option<Vec<UserPackage>>,
    user_status: Option<String>,
}

impl ChapterListResponse {
    pub(crate) fn into_chapters(self, hide_locked: bool) -> Vec<SChapter> {
        let logged_in = self
            .user_status
            .as_deref()
            .is_some_and(|status| status != "guest");
        let owned: HashSet<i64> = self
            .user_packages
            .unwrap_or_default()
            .into_iter()
            .map(|package| package.id)
            .collect();
        self.packages
            .iter()
            .filter(|package| !hide_locked || !package.is_locked(logged_in, &owned))
            .map(|package| package.to_chapter(logged_in, &owned))
            .collect()
    }
}

#[derive(serde::Deserialize)]
struct UserPackage {
    id: i64,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterPackage {
    id: i64,
    number: f32,
    name: Option<String>,
    point: Option<i64>,
    fair_info: Option<FairInfo>,
}

impl ChapterPackage {
    fn download_path(&self, logged_in: bool, owned: bool) -> &'static str {
        if owned {
            "download"
        } else if has_end(self.fair_info.as_ref().and_then(|fair| fair.free.as_ref())) {
            "free_download"
        } else if has_end(self.fair_info.as_ref().and_then(|fair| fair.trial.as_ref())) {
            "trial_download"
        } else if self.point == Some(0) && !logged_in {
            "free_download"
        } else {
            "download"
        }
    }

    fn is_locked(&self, logged_in: bool, owned: &HashSet<i64>) -> bool {
        let owned = owned.contains(&self.id);
        self.download_path(logged_in, owned) == "download" && !owned
    }

    fn to_chapter(&self, logged_in: bool, owned_ids: &HashSet<i64>) -> SChapter {
        let owned = owned_ids.contains(&self.id);
        let lock = if self.is_locked(logged_in, owned_ids) {
            "🔒 "
        } else {
            ""
        };
        let path = self.download_path(logged_in, owned);
        let number = self.number.to_string();
        let number = number.strip_suffix(".0").unwrap_or(&number);
        let name = match self.name.as_deref() {
            Some(name) if !name.trim().is_empty() => name.to_owned(),
            _ => format!("{number}巻"),
        };
        SChapter {
            url: format!("{}/{path}", self.id),
            name: format!("{lock}{name}"),
            chapter_number: self.number,
            ..SChapter::default()
        }
    }
}

fn has_end(readable: Option<&Readable>) -> bool {
    readable
        .and_then(|readable| readable.end_at.as_ref())
        .is_some()
}

#[derive(serde::Deserialize)]
struct FairInfo {
    free: Option<Readable>,
    trial: Option<Readable>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Readable {
    end_at: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(json: &str) -> ChapterListResponse {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn locked_packages_are_flagged_and_kept() {
        let response = package(
            r#"{"packages":[{"id":5,"number":1,"name":null,"point":300,"fairInfo":null}],
                "userPackages":null,"userStatus":"guest"}"#,
        );
        let chapters = response.into_chapters(false);
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().url, "5/download");
        assert_eq!(chapters.first().unwrap().name, "🔒 1巻");
        assert!((chapters.first().unwrap().chapter_number - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn hide_locked_drops_paid_packages() {
        let response = package(
            r#"{"packages":[{"id":5,"number":2.5,"name":" Paid ","point":300,"fairInfo":null},
                {"id":6,"number":3,"name":"","point":0,"fairInfo":null}],
                "userPackages":null,"userStatus":"guest"}"#,
        );
        let chapters = response.into_chapters(true);
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().name, "3巻");
        assert_eq!(chapters.first().unwrap().url, "6/free_download");
    }

    #[test]
    fn owned_packages_download_directly() {
        let response = package(
            r#"{"packages":[{"id":5,"number":1,"name":"A","point":300,"fairInfo":null}],
                "userPackages":[{"id":5}],"userStatus":"member"}"#,
        );
        let chapters = response.into_chapters(true);
        assert_eq!(chapters.first().unwrap().url, "5/download");
        assert_eq!(chapters.first().unwrap().name, "A");
    }

    #[test]
    fn trial_and_free_fairs_change_the_path() {
        let response = package(
            r#"{"packages":[
                {"id":1,"number":1,"name":null,"point":300,"fairInfo":{"free":{"endAt":"x"},"trial":null}},
                {"id":2,"number":2,"name":null,"point":300,"fairInfo":{"free":null,"trial":{"endAt":"x"}}}],
                "userPackages":[],"userStatus":null}"#,
        );
        let chapters = response.into_chapters(false);
        assert_eq!(chapters.first().unwrap().url, "1/free_download");
        assert_eq!(chapters.first().unwrap().name, "1巻");
        assert_eq!(chapters.get(1).unwrap().url, "2/trial_download");
    }
}
