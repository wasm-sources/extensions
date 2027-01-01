use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FeaturedResponse {
    pub featured: Featured,
}

#[derive(Deserialize)]
pub(crate) struct Featured {
    pub sections: Vec<Section>,
}

#[derive(Deserialize)]
pub(crate) struct Section {
    #[serde(default)]
    pub items: Vec<SectionItem>,
}

#[derive(Deserialize)]
pub(crate) struct SectionItem {
    #[serde(rename = "mangaID")]
    pub manga_id: i64,
    pub title: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchResponse {
    pub honshi_mangas: Vec<HonshiManga>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HonshiManga {
    #[serde(rename = "mangaID")]
    pub manga_id: i64,
    pub title: String,
    pub search_keywords: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct DetailsResponse {
    pub result: MangaDetails,
}

#[derive(Deserialize)]
pub(crate) struct MangaDetails {
    pub id: i64,
    pub title: String,
    pub description: Option<String>,
    pub authors: Option<Vec<Author>>,
    pub tags: Option<Tags>,
    pub episodes: Vec<Episode>,
}

#[derive(Deserialize)]
pub(crate) struct Author {
    pub name: String,
}

#[derive(Deserialize)]
pub(crate) struct Tags {
    pub genre: Option<Vec<Tag>>,
    pub subgenre: Option<Vec<Tag>>,
    pub original: Option<Vec<Tag>>,
}

#[derive(Deserialize)]
pub(crate) struct Tag {
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Episode {
    pub id: i64,
    pub volume: f32,
    pub display_volume: Option<String>,
    pub published_date: Option<i64>,
    pub expired_date: Option<i64>,
    pub downloadable_date: i64,
    pub appeared_date: Option<i64>,
    pub free_rental_status: Option<FreeRentalStatus>,
    pub coin_rental_status: Option<CoinRentalStatus>,
    pub movie_rental_status: Option<MovieRentalStatus>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FreeRentalStatus {
    #[serde(rename = "freeRentalStartedDate")]
    pub started: Option<i64>,
    #[serde(rename = "freeRentalExpiredDate")]
    pub expired: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CoinRentalStatus {
    #[serde(rename = "purchasedDate")]
    pub purchased: Option<i64>,
    #[serde(rename = "coinRentalStartedDate")]
    pub started: Option<i64>,
    #[serde(rename = "coinRentalExpiredDate")]
    pub expired: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MovieRentalStatus {
    #[serde(rename = "movieRentalStartedDate")]
    pub started: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImagesResponse {
    pub image_urls: Vec<String>,
    pub mask: i64,
}

pub(crate) fn thumbnail(manga_id: i64) -> String {
    format!(
        "https://image-c.cdn.mangabox.me/image/upload/manga_episode_grid/manga_episode_grid_{manga_id}.png"
    )
}
