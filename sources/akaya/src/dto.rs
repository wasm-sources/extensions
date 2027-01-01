use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct ChapterData {
    #[serde(default)]
    images: Option<Vec<ChapterImage>>,
}

impl ChapterData {
    #[must_use]
    pub(crate) fn sorted_images(&self) -> Vec<ChapterImage> {
        let mut images = self.images.clone().unwrap_or_default();
        images.sort_by_key(|image| image.order_sort);
        images
    }
}

#[derive(Clone, Deserialize)]
pub(crate) struct ChapterImage {
    pub image: String,
    #[serde(rename = "order_sort", default)]
    pub order_sort: i32,
}

#[derive(Deserialize)]
pub(crate) struct LivewireResponse {
    #[serde(default)]
    components: Vec<LivewireComponent>,
}

impl LivewireResponse {
    #[must_use]
    pub(crate) fn first(&self) -> Option<&LivewireComponent> {
        self.components.first()
    }
}

#[derive(Deserialize)]
pub(crate) struct LivewireComponent {
    pub snapshot: Option<String>,
    pub effects: Option<LivewireEffects>,
}

#[derive(Deserialize)]
pub(crate) struct LivewireEffects {
    pub html: Option<String>,
}
