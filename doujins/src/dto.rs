use serde::Deserialize;

#[derive(Deserialize)]
pub struct FoldersDto {
    pub folders: Vec<FolderDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderDto {
    pub link: String,
    pub name: String,
    pub artist_list: String,
    #[serde(default)]
    pub tags: Vec<TagDto>,
    pub thumbnail2: String,
}

#[derive(Deserialize)]
pub struct TagDto {
    pub tag: String,
}
