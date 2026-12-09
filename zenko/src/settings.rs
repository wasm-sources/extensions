use std::sync::Mutex;

pub const LANGUAGE_PREF: &str = "TitleLanguagePref";
pub const LANGUAGE_PREF_TITLE: &str = "Вибір мови на обкладинці";
pub const GENRES_PREF: &str = "pref_genres_exclude";
pub const GENRES_PREF_TITLE: &str = "Приховані жанри";
pub const GENRES_PREF_DIALOG: &str = "Виберіть жанри які потрібно сховати";
pub const SITE_AGE_PREF: &str = "site_age_categories";
pub const SITE_AGE_PREF_TITLE: &str = "Вікові обмеження";
pub const SITE_AGE_PREF_DIALOG: &str = "Контент з обраними віковими обмеженнями буде відображатися";
pub const SITE_AGE_PREF_ALL: &str = "Всі категорії (без обмежень)";
pub const SITE_CATEGORIES_PREF: &str = "site_hidden_categories";
pub const SITE_CATEGORIES_PREF_TITLE: &str = "Приховані категорії";
pub const SITE_CATEGORIES_PREF_DIALOG: &str = "Оберіть категорії які не будуть відображатися";
pub const SITE_CATEGORIES_DEFAULT: &str = "RANOBE";
pub const SITE_PREF_EXPLANATION: &str = "\n\nⓘ Усі налаштування приховування та відображення контенту застосовуються до пошуку за назвою, \"Популярне\" та \"Новинки\".\nПошук без обмежень можливий у \"Фільтри\"";

pub struct Settings {
    language: Mutex<String>,
    age: Mutex<Vec<String>>,
    genres: Mutex<Vec<String>>,
    categories: Mutex<Vec<String>>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: Mutex::new("ua".to_owned()),
            age: Mutex::new(Vec::new()),
            genres: Mutex::new(Vec::new()),
            categories: Mutex::new(vec![SITE_CATEGORIES_DEFAULT.to_owned()]),
        }
    }
}

impl Settings {
    fn read(slot: &Mutex<Vec<String>>, fallback: &[&str]) -> Vec<String> {
        slot.lock().map_or_else(
            |_| fallback.iter().map(|value| (*value).to_owned()).collect(),
            |values| values.clone(),
        )
    }

    pub fn language(&self) -> String {
        self.language
            .lock()
            .map_or_else(|_| "ua".to_owned(), |value| value.clone())
    }

    pub fn age(&self) -> Vec<String> {
        Self::read(&self.age, &[])
    }

    pub fn genres(&self) -> Vec<String> {
        Self::read(&self.genres, &[])
    }

    pub fn categories(&self) -> Vec<String> {
        Self::read(&self.categories, &[SITE_CATEGORIES_DEFAULT])
    }

    pub fn set_language(&self, value: &str) {
        if let Ok(mut slot) = self.language.lock() {
            slot.clone_from(&value.to_owned());
        }
    }

    pub fn set_age(&self, values: Vec<String>) {
        if let Ok(mut slot) = self.age.lock() {
            *slot = values;
        }
    }

    pub fn set_genres(&self, values: Vec<String>) {
        if let Ok(mut slot) = self.genres.lock() {
            *slot = values;
        }
    }

    pub fn set_categories(&self, values: Vec<String>) {
        if let Ok(mut slot) = self.categories.lock() {
            *slot = values;
        }
    }
}
