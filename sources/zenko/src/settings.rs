use std::sync::Mutex;

pub(crate) const LANGUAGE_PREF: &str = "TitleLanguagePref";
pub(crate) const LANGUAGE_PREF_TITLE: &str = "Вибір мови на обкладинці";
pub(crate) const GENRES_PREF: &str = "pref_genres_exclude";
pub(crate) const GENRES_PREF_TITLE: &str = "Приховані жанри";
pub(crate) const GENRES_PREF_DIALOG: &str = "Виберіть жанри які потрібно сховати";
pub(crate) const SITE_AGE_PREF: &str = "site_age_categories";
pub(crate) const SITE_AGE_PREF_TITLE: &str = "Вікові обмеження";
pub(crate) const SITE_AGE_PREF_DIALOG: &str =
    "Контент з обраними віковими обмеженнями буде відображатися";
pub(crate) const SITE_AGE_PREF_ALL: &str = "Всі категорії (без обмежень)";
pub(crate) const SITE_CATEGORIES_PREF: &str = "site_hidden_categories";
pub(crate) const SITE_CATEGORIES_PREF_TITLE: &str = "Приховані категорії";
pub(crate) const SITE_CATEGORIES_PREF_DIALOG: &str =
    "Оберіть категорії які не будуть відображатися";
pub(crate) const SITE_CATEGORIES_DEFAULT: &str = "RANOBE";
pub(crate) const SITE_PREF_EXPLANATION: &str = "\n\nⓘ Усі налаштування приховування та відображення контенту застосовуються до пошуку за назвою, \"Популярне\" та \"Новинки\".\nПошук без обмежень можливий у \"Фільтри\"";

pub(crate) struct Settings {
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

    pub(crate) fn language(&self) -> String {
        self.language
            .lock()
            .map_or_else(|_| "ua".to_owned(), |value| value.clone())
    }

    pub(crate) fn age(&self) -> Vec<String> {
        Self::read(&self.age, &[])
    }

    pub(crate) fn genres(&self) -> Vec<String> {
        Self::read(&self.genres, &[])
    }

    pub(crate) fn categories(&self) -> Vec<String> {
        Self::read(&self.categories, &[SITE_CATEGORIES_DEFAULT])
    }

    pub(crate) fn set_language(&self, value: &str) {
        if let Ok(mut slot) = self.language.lock() {
            slot.clone_from(&value.to_owned());
        }
    }

    pub(crate) fn set_age(&self, values: Vec<String>) {
        if let Ok(mut slot) = self.age.lock() {
            *slot = values;
        }
    }

    pub(crate) fn set_genres(&self, values: Vec<String>) {
        if let Ok(mut slot) = self.genres.lock() {
            *slot = values;
        }
    }

    pub(crate) fn set_categories(&self, values: Vec<String>) {
        if let Ok(mut slot) = self.categories.lock() {
            *slot = values;
        }
    }
}
