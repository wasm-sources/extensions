use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct FoldersDto {
    pub folders: Vec<FolderDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FolderDto {
    pub link: String,
    pub name: String,
    pub artist_list: String,
    #[serde(default)]
    pub tags: Vec<TagDto>,
    pub thumbnail2: String,
}

#[derive(Deserialize)]
pub(crate) struct TagDto {
    pub tag: String,
}
