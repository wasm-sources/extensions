use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct SeriesResponse {
    pub total: i64,
    pub results: Vec<SeriesResult>,
}

#[derive(Deserialize)]
pub(crate) struct SeriesResult {
    pub title_id: i64,
    pub title_name: String,
}

#[derive(Deserialize)]
pub(crate) struct DetailsResponse {
    pub title: Title,
    pub episodes: Vec<Episode>,
}

#[derive(Deserialize)]
pub(crate) struct Title {
    pub name: String,
    pub summary: Option<String>,
    pub vertical_thumbnail_url: Option<String>,
    pub artists: Option<Vec<NamedEntity>>,
    pub genres: Option<Vec<NamedEntity>>,
    pub sub_genres: Option<Vec<NamedEntity>>,
    pub tags: Option<Vec<NamedEntity>>,
    pub is_completed: Option<bool>,
    pub is_mature: Option<bool>,
    pub agency: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct NamedEntity {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct Episode {
    pub id: i64,
    pub number: String,
    pub start_at: Option<String>,
    pub is_free: Option<bool>,
    pub was_purchased: Option<bool>,
    pub display_order: Option<i64>,
}

impl Episode {
    pub(crate) fn is_locked(&self) -> bool {
        self.is_free == Some(false) && self.was_purchased == Some(false)
    }
}

#[derive(Deserialize)]
pub(crate) struct ViewerResponse {
    pub image_data: Option<Vec<ImageData>>,
}

#[derive(Deserialize)]
pub(crate) struct ImageData {
    pub path: String,
}

#[derive(Deserialize)]
pub(crate) struct PageResponse {
    pub encrypted_image: String,
    pub iv: String,
    pub salt: String,
    pub iterations: u32,
    pub kms_encrypted_data_key: String,
    pub file_name: String,
}

#[derive(Deserialize)]
pub(crate) struct KeyResponse {
    pub decrypted_key: String,
}

impl Title {
    pub(crate) fn genres(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        let groups = [&self.genres, &self.sub_genres, &self.tags];
        for group in groups {
            for entity in group.iter().flatten() {
                if !names.contains(&entity.name) {
                    names.push(entity.name.clone());
                }
            }
        }
        names
    }
}
