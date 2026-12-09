use serde::Deserialize;

#[derive(Deserialize)]
pub struct ArchiveFilterDto {
    pub data: ArchiveFilterDataDto,
}

#[derive(Deserialize)]
pub struct ArchiveFilterDataDto {
    pub html: String,
}
