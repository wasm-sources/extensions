use serde::Deserialize;

#[derive(Deserialize)]
pub struct SearchAjaxResponseDto {
    #[serde(default)]
    success: bool,
    data: Option<SearchAjaxDataDto>,
}

#[derive(Deserialize)]
pub struct SearchAjaxDataDto {
    series: Option<Vec<SearchSeriesDto>>,
}

#[derive(Deserialize)]
pub struct SearchSeriesDto {
    pub title: String,
    pub url: String,
    pub thumbnail: Option<String>,
}

impl SearchAjaxResponseDto {
    pub fn series(self) -> Vec<SearchSeriesDto> {
        if !self.success {
            return Vec::new();
        }
        self.data.and_then(|data| data.series).unwrap_or_default()
    }
}

#[derive(Deserialize)]
pub struct ChaptersAjaxResponseDto {
    #[serde(default)]
    success: bool,
    data: Option<ChaptersAjaxDataDto>,
}

#[derive(Deserialize)]
pub struct ChaptersAjaxDataDto {
    pub html: Option<String>,
    pub pagination: Option<String>,
}

impl ChaptersAjaxResponseDto {
    pub fn data(self) -> Option<ChaptersAjaxDataDto> {
        if self.success { self.data } else { None }
    }
}

#[derive(Clone, Deserialize)]
pub struct FilterOption {
    pub name: String,
    pub slug: String,
}
