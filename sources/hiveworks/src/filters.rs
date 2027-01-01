use ext_common::api::Filter;

pub(crate) struct UriSelect {
    pub name: &'static str,
    pub param: &'static str,
    pub values: &'static [(&'static str, &'static str)],
}

pub(crate) static UPDATE_DAY: UriSelect = UriSelect {
    name: "Update Day",
    param: "update-day",
    values: &[
        ("all", "All"),
        ("monday", "Monday"),
        ("tuesday", "Tuesday"),
        ("wednesday", "Wednesday"),
        ("thursday", "Thursday"),
        ("friday", "Friday"),
        ("saturday", "Saturday"),
        ("sunday", "Sunday"),
    ],
};

pub(crate) static RATING: UriSelect = UriSelect {
    name: "Rating",
    param: "age",
    values: &[
        ("all", "All"),
        ("everyone", "Everyone"),
        ("teen", "Teen"),
        ("young-adult", "Young Adult"),
        ("mature", "Mature"),
    ],
};

pub(crate) static GENRE: UriSelect = UriSelect {
    name: "Genre",
    param: "genre",
    values: &[
        ("all", "All"),
        ("action/adventure", "Action/Adventure"),
        ("animated", "Animated"),
        ("autobio", "Autobio"),
        ("comedy", "Comedy"),
        ("drama", "Drama"),
        ("dystopian", "Dystopian"),
        ("fairytale", "Fairytale"),
        ("fantasy", "Fantasy"),
        ("finished", "Finished"),
        ("historical-fiction", "Historical Fiction"),
        ("horror", "Horror"),
        ("lgbt", "LGBT"),
        ("mystery", "Mystery"),
        ("romance", "Romance"),
        ("sci-fi", "Science Fiction"),
        ("slice-of-life", "Slice of Life"),
        ("steampunk", "Steampunk"),
        ("superhero", "Superhero"),
        ("urban-fantasy", "Urban Fantasy"),
    ],
};

pub(crate) static TITLE: UriSelect = UriSelect {
    name: "Title",
    param: "alpha",
    values: &[
        ("all", "All"),
        ("a", "A"),
        ("b", "B"),
        ("c", "C"),
        ("d", "D"),
        ("e", "E"),
        ("f", "F"),
        ("g", "G"),
        ("h", "H"),
        ("i", "I"),
        ("j", "J"),
        ("k", "K"),
        ("l", "L"),
        ("m", "M"),
        ("n", "N"),
        ("o", "O"),
        ("p", "P"),
        ("q", "Q"),
        ("r", "R"),
        ("s", "S"),
        ("t", "T"),
        ("u", "U"),
        ("v", "V"),
        ("w", "W"),
        ("x", "X"),
        ("y", "Y"),
        ("z", "Z"),
        ("numbers-symbols", "Numbers / Symbols"),
    ],
};

pub(crate) static SORT: UriSelect = UriSelect {
    name: "Sort By",
    param: "sortby",
    values: &[("none", "None"), ("a-z", "A-Z"), ("z-a", "Z-A")],
};

pub(crate) const ORIGINALS: i32 = 9;
pub(crate) const KIDS: i32 = 10;
pub(crate) const COMPLETED: i32 = 11;
pub(crate) const HIATUS: i32 = 12;

pub(crate) fn select_at(position: i32) -> Option<&'static UriSelect> {
    match position {
        2 => Some(&UPDATE_DAY),
        3 => Some(&RATING),
        4 => Some(&GENRE),
        5 => Some(&TITLE),
        6 => Some(&SORT),
        _ => None,
    }
}

fn select_filter(select: &UriSelect) -> Filter {
    Filter::Select {
        name: select.name.to_owned(),
        values: select
            .values
            .iter()
            .map(|(_, label)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

fn checkbox(name: &str) -> Filter {
    Filter::CheckBox {
        name: name.to_owned(),
        default: false,
    }
}

fn separator() -> Filter {
    Filter::Separator {
        name: String::new(),
    }
}

fn header(name: &str) -> Filter {
    Filter::Header {
        name: name.to_owned(),
    }
}

pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        header("Only one filter can be used at a time"),
        separator(),
        select_filter(&UPDATE_DAY),
        select_filter(&RATING),
        select_filter(&GENRE),
        select_filter(&TITLE),
        select_filter(&SORT),
        separator(),
        header("Extra Lists"),
        checkbox("Original Comics"),
        checkbox("Kids Comics"),
        checkbox("Completed Comics"),
        checkbox("On Hiatus Comics"),
    ]
}
