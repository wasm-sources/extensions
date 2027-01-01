use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct ArchiveFilterDto {
    pub data: ArchiveFilterDataDto,
}

#[derive(Deserialize)]
pub(crate) struct ArchiveFilterDataDto {
    pub html: String,
}
