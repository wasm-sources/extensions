pub(crate) struct Strings {
    pub status_filter_title: &'static str,
    pub status_filter_all: &'static str,
    pub status_filter_ongoing: &'static str,
    pub status_filter_completed: &'static str,
    pub status_filter_canceled: &'static str,
    pub status_filter_dropped: &'static str,
    pub status_filter_coming_soon: &'static str,
    pub status_filter_mass_released: &'static str,

    pub type_filter_title: &'static str,
    pub type_filter_all: &'static str,
    pub type_filter_manga: &'static str,
    pub type_filter_manhua: &'static str,
    pub type_filter_manhwa: &'static str,
    pub type_filter_russian: &'static str,
    pub type_filter_spanish: &'static str,

    pub sort_by_title: &'static str,
    pub sort_by_last_chapter: &'static str,
    pub sort_by_views: &'static str,
    pub sort_by_added_date: &'static str,
    pub sort_by_chapters_count: &'static str,
    pub sort_by_alphabetical: &'static str,

    pub sort_direction_title: &'static str,
    pub sort_direction_descending: &'static str,
    pub sort_direction_ascending: &'static str,

    pub genre_filter_header: &'static str,
    pub genre_filter_title: &'static str,

    pub show_inaccessible_title: &'static str,
    pub filter_fetch_hint: &'static str,
}

const EN: Strings = Strings {
    status_filter_title: "Status",
    status_filter_all: "ALL",
    status_filter_ongoing: "Ongoing",
    status_filter_completed: "Completed",
    status_filter_canceled: "Canceled",
    status_filter_dropped: "Dropped",
    status_filter_coming_soon: "Coming Soon",
    status_filter_mass_released: "Mass Released",

    type_filter_title: "Type",
    type_filter_all: "ALL",
    type_filter_manga: "Manga",
    type_filter_manhua: "Manhua",
    type_filter_manhwa: "Manhwa",
    type_filter_russian: "Russian",
    type_filter_spanish: "Spanish",

    sort_by_title: "Sort",
    sort_by_last_chapter: "Latest Update",
    sort_by_views: "Popularity",
    sort_by_added_date: "Date Added",
    sort_by_chapters_count: "Chapter Count",
    sort_by_alphabetical: "A-Z",

    sort_direction_title: "Sort direction",
    sort_direction_descending: "Descending",
    sort_direction_ascending: "Ascending",

    genre_filter_header: "Genres filter may not work for all sources",
    genre_filter_title: "Genres",

    show_inaccessible_title: "Show inaccessible chapters",
    filter_fetch_hint: "Tap 'Reset' to load filters",
};

const AR: Strings = Strings {
    status_filter_title: "الحالة",
    status_filter_all: "الكل",
    status_filter_ongoing: "جارٍ",
    status_filter_completed: "مكتمل",
    status_filter_canceled: "ملغى",
    status_filter_dropped: "مُتوقف",
    status_filter_coming_soon: "قريباً",
    status_filter_mass_released: "إصدار جماعي",

    type_filter_title: "النوع",
    type_filter_all: "الكل",
    type_filter_manga: "مانجا",
    type_filter_manhua: "مانها صينية",
    type_filter_manhwa: "مانهوا كورية",
    type_filter_russian: "روسي",
    type_filter_spanish: "إسباني",

    sort_by_title: "ترتيب حسب",
    sort_by_last_chapter: "نزول الفصل",
    sort_by_views: "الشعبية",
    sort_by_added_date: "الإضافة",
    sort_by_chapters_count: "عدد الفصول",
    sort_by_alphabetical: "أ-ي",

    sort_direction_title: "فرز الترتيب",
    sort_direction_descending: "تنازليا",
    sort_direction_ascending: "تصاعديا",

    genre_filter_header: "قد لا يعمل تصفية التصنيفات مع جميع المصادر",
    genre_filter_title: "التصنيفات",

    show_inaccessible_title: "عرض الفصول المدفوعة",
    filter_fetch_hint: "اضغط على 'إعادة تعيين' لتحميل الفلاتر",
};

#[must_use]
pub(crate) fn strings(lang: &str) -> &'static Strings {
    match lang {
        "ar" => &AR,
        _ => &EN,
    }
}
