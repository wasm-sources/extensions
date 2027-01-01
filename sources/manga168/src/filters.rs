use ext_common::api::{Filter, FilterChange};

pub(crate) const SORT_VALUES: &[&str] = &["Latest updates", "Most popular"];
pub(crate) const STATUS_VALUES: &[&str] = &["All", "Ongoing", "Completed", "On hiatus"];

pub(crate) const GENRE_VALUES: &[&str] = &[
    "All",
    "Action ต่อสู้",
    "Adult ผู้ใหญ่",
    "Adventure ผจญภัย",
    "Comedy ตลก",
    "Doujin โดจิน",
    "Drama ดราม่า",
    "Ecchi ลามก",
    "Fantasy แฟนตาซี",
    "Gender Bender",
    "Harem",
    "Hentai",
    "Historical ย้อนยุค",
    "Horror สยองขวัญ",
    "Isekai ต่างโลก",
    "Josei โจเซย์",
    "Manhua มังฮัว",
    "Manhwa มังฮวา",
    "Martial Arts จอมยุทธ์",
    "Mature ผู้ใหญ่",
    "Mystery ลึกลับ",
    "Psychological จิตวิทยา",
    "Romance โรแมนซ์",
    "School Life ชีวิตประจำวัน",
    "Sci-fi ไซ-ไฟ",
    "Seinen เซ็นเน็น",
    "Shoujo โชโจ",
    "Shoujo Ai",
    "Shounen โชเน็น",
    "Shounen Ai",
    "Slice of Life ชีวิตประจำวัน",
    "Smut",
    "Sports",
    "Supernatural เหนือธรรมชาติ",
    "Tragedy โศกนาฏกรรม",
    "Yaoi",
    "Yuri",
];

fn select(name: &str, values: &[&str]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: values.iter().map(|value| (*value).to_owned()).collect(),
        default: 0,
    }
}

pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        select("Sort by", SORT_VALUES),
        select("Status", STATUS_VALUES),
        select("Genre", GENRE_VALUES),
    ]
}

pub(crate) fn select_index(changes: &[FilterChange], position: i32) -> usize {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

pub(crate) fn genre_value(changes: &[FilterChange]) -> Option<String> {
    let index = select_index(changes, 2);
    if index == 0 {
        return None;
    }
    GENRE_VALUES.get(index).map(|value| (*value).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_genre_entry_selects_nothing() {
        let change = |index: i32| FilterChange {
            position: 2,
            select_state: Some(index),
            ..FilterChange::default()
        };
        assert_eq!(genre_value(&[change(0)]), None);
        assert_eq!(genre_value(&[change(4)]), Some("Comedy ตลก".to_owned()));
        assert_eq!(genre_value(&[]), None);
    }
}
