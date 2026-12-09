use serde::Deserialize;

#[derive(Deserialize)]
pub struct ChapterData {
    #[serde(default)]
    images: Option<Vec<ChapterImage>>,
}

impl ChapterData {
    #[must_use]
    pub fn sorted_images(&self) -> Vec<ChapterImage> {
        let mut images = self.images.clone().unwrap_or_default();
        images.sort_by_key(|image| image.order_sort);
        images
    }
}

#[derive(Clone, Deserialize)]
pub struct ChapterImage {
    pub image: String,
    #[serde(rename = "order_sort", default)]
    pub order_sort: i32,
}

#[derive(Deserialize)]
pub struct LivewireResponse {
    #[serde(default)]
    components: Vec<LivewireComponent>,
}

impl LivewireResponse {
    #[must_use]
    pub fn first(&self) -> Option<&LivewireComponent> {
        self.components.first()
    }
}

#[derive(Deserialize)]
pub struct LivewireComponent {
    pub snapshot: Option<String>,
    pub effects: Option<LivewireEffects>,
}

#[derive(Deserialize)]
pub struct LivewireEffects {
    pub html: Option<String>,
}
