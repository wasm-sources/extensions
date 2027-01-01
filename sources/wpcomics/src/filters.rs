use ext_common::api::{Filter, FilterChange};

use crate::i18n;
use crate::sites::{Quirk, Site};

const FILTER_HINT: &str = "Tap 'Reset' to load filters";

pub(crate) const TOP_TRUYEN_STATIC_GENRES: &[(&str, &str)] = &[
    ("", "Tất cả"),
    ("action", "Action"),
    ("truong-thanh", "Adult"),
    ("phieu-luu", "Adventure"),
    ("anime", "Anime"),
    ("chuyen-sinh", "Chuyển Sinh"),
    ("comedy", "Comedy"),
    ("nau-an", "Cooking"),
    ("comic", "Comic"),
    ("co-dai", "Cổ Đại"),
    ("drama", "Drama"),
    ("dam-my", "Đam Mỹ"),
    ("ecchi", "Ecchi"),
    ("fantasy", "Fantasy"),
    ("harem", "Harem"),
    ("historical", "Historical"),
    ("horror", "Horror"),
    ("live-action", "Live action"),
    ("manga", "Manga"),
    ("manhua", "Manhua"),
    ("manhwa", "Manhwa"),
    ("martial-arts", "Martial Arts"),
    ("mature", "Mature"),
    ("mystery", "Mystery"),
    ("mecha", "Mecha"),
    ("ngon-tinh", "Ngôn Tình"),
    ("one-shot", "One shot"),
    ("psychological", "Psychological"),
    ("romance", "Romance"),
    ("school-life", "School Life"),
    ("shoujo", "Shoujo"),
    ("shoujo-ai", "Shoujo Ai"),
    ("shounen", "Shounen"),
    ("slice-of-life", "Slice of Life"),
    ("seinen", "Seinen"),
    ("smut", "Smut"),
    ("sci-fi", "Sci-fi"),
    ("soft-yaoi", "Soft Yaoi"),
    ("soft-yuri", "Soft Yuri"),
    ("sports", "Sports"),
    ("supernatural", "Supernatural"),
    ("josei", "Josei"),
    ("thieu-nhi", "Thiếu Nhi"),
    ("trinh-tham", "Trinh Thám"),
    ("truyen-mau", "Truyện Màu"),
    ("tragedy", "Tragedy"),
    ("webtoon", "Webtoon"),
    ("xuyen-khong", "Xuyên Không"),
    ("gender-bender", "Gender Bender"),
    ("yuri", "Yuri"),
    ("he-thong", "Hệ Thống"),
    ("yaoi", "Yaoi"),
];

const NET_TRUYEN_VIET_WEBSITES: &[(Option<&str>, &str)] = &[
    (None, "Tất cả"),
    (Some("/tag/truyenqq"), "TruyenQQ"),
    (Some("/tag/blogtruyen"), "BlogTruyen"),
    (Some("/tag/teamlanhlung"), "TeamLanhLung"),
    (Some("/tag/tusachxinhxinh"), "Tủ Sách Xinh Xinh"),
    (Some("/tag/truyengihot"), "TruyenGiHot"),
    (Some("/tag/tutientruyen"), "Tu Tiên Truyện"),
    (Some("/tag/ungtycomics"), "UngtyComics"),
    (Some("/tag/vycomycs"), "VyComycs - Tủ Sách Nhỏ"),
    (Some("/tag/baotangtruyen"), "Bảo Tàng Truyện"),
    (Some("/tag/dualeotruyen"), "Dưa Leo Truyện"),
    (Some("/tag/fastscan"), "Fastscan"),
    (Some("/tag/cmanga"), "CManga"),
    (Some("/tag/fuhu"), "FuHu"),
    (Some("/tag/soaicacomic"), "Soái Ca Comic"),
    (Some("/tag/vlogtruyen"), "VlogTruyen"),
    (Some("/tag/toptruyen"), "TopTruyện"),
];

pub(crate) struct SelectedFilters {
    pub status: Option<String>,
    pub sort: Option<String>,
    pub genre: Option<String>,
    pub website: Option<String>,
}

pub(crate) fn status_list(site: &Site) -> Vec<(Option<&'static str>, &'static str)> {
    let intl = i18n::for_lang(&site.lang);
    if site.has_quirk(Quirk::Raw18DetailsAndStatus) {
        return vec![
            (None, "更新日時"),
            (Some("15"), "新作"),
            (Some("10"), "閲覧数"),
            (Some("20"), "お気に入り"),
            (Some("30"), "章の数"),
        ];
    }
    if site.has_quirk(Quirk::BlKomikStatusAndSort) {
        return vec![
            (None, intl.status_all),
            (Some("0"), intl.status_ongoing),
            (Some("1"), intl.status_completed),
        ];
    }
    if site.has_quirk(Quirk::Raw18DetailsAndStatus) {
        return Vec::new();
    }
    vec![
        (None, intl.status_all),
        (Some("1"), intl.status_ongoing),
        (Some("2"), intl.status_completed),
    ]
}

pub(crate) fn sort_list(site: &Site) -> Vec<(Option<&'static str>, &'static str)> {
    let intl = i18n::for_lang(&site.lang);
    if site.has_quirk(Quirk::BlKomikStatusAndSort) {
        return vec![
            (None, intl.sort_updated),
            (Some("15"), intl.sort_new),
            (Some("10"), intl.sort_top_all),
            (Some("11"), intl.sort_top_month),
            (Some("12"), intl.sort_top_week),
            (Some("13"), intl.sort_top_day),
            (Some("20"), intl.sort_follow),
            (Some("30"), intl.sort_chapter),
        ];
    }
    if site.net_truyen_sort {
        return vec![
            (None, intl.sort_updated),
            (Some("15"), intl.sort_new),
            (Some("10"), intl.sort_top_all),
            (Some("11"), intl.sort_top_month),
            (Some("12"), intl.sort_top_week),
            (Some("13"), intl.sort_top_day),
            (Some("19"), intl.sort_top_follow),
            (Some("20"), intl.sort_follow),
            (Some("25"), intl.sort_comment),
            (Some("30"), intl.sort_chapter),
        ];
    }
    Vec::new()
}

pub(crate) fn effective_genres(
    site: &Site,
    fetched: Option<&[(Option<String>, String)]>,
) -> Vec<(Option<String>, String)> {
    if let Some(list) = fetched
        && !list.is_empty()
    {
        return list.to_vec();
    }
    if site.has_quirk(Quirk::TopTruyenStaticGenres) {
        return TOP_TRUYEN_STATIC_GENRES
            .iter()
            .map(|(slug, name)| {
                let value = (!slug.is_empty()).then(|| (*slug).to_owned());
                (value, (*name).to_owned())
            })
            .collect();
    }
    Vec::new()
}

pub(crate) fn build_filters(
    site: &Site,
    fetched_genres: Option<&[(Option<String>, String)]>,
) -> Vec<Filter> {
    let intl = i18n::for_lang(&site.lang);
    let mut out = Vec::new();
    let statuses = status_list(site);
    let sorts = sort_list(site);
    let genres = effective_genres(site, fetched_genres);

    if site.has_quirk(Quirk::NetTruyenViet) {
        out.push(Filter::Header {
            name: "Lưu ý: Bộ lọc không dùng chung được với tìm kiếm".to_owned(),
        });
        out.push(Filter::Separator {
            name: String::new(),
        });
        if !genres.is_empty() {
            out.push(Filter::Select {
                name: intl.genre.to_owned(),
                values: genres.iter().map(|(_, label)| label.clone()).collect(),
                default: 0,
            });
        }
        out.push(Filter::Select {
            name: "Website".to_owned(),
            values: NET_TRUYEN_VIET_WEBSITES
                .iter()
                .map(|(_, label)| (*label).to_owned())
                .collect(),
            default: 0,
        });
        out.push(Filter::Select {
            name: intl.sort.to_owned(),
            values: sorts.iter().map(|(_, label)| (*label).to_owned()).collect(),
            default: 0,
        });
        out.push(Filter::Select {
            name: intl.status.to_owned(),
            values: statuses
                .iter()
                .map(|(_, label)| (*label).to_owned())
                .collect(),
            default: 0,
        });
    } else if site.has_quirk(Quirk::Raw18DetailsAndStatus) {
        out.push(Filter::Select {
            name: "並び替え".to_owned(),
            values: sorts.iter().map(|(_, label)| (*label).to_owned()).collect(),
            default: 0,
        });
        if !genres.is_empty() {
            out.push(Filter::Select {
                name: intl.genre.to_owned(),
                values: genres.iter().map(|(_, label)| label.clone()).collect(),
                default: 0,
            });
        }
    } else {
        out.push(Filter::Select {
            name: intl.status.to_owned(),
            values: statuses
                .iter()
                .map(|(_, label)| (*label).to_owned())
                .collect(),
            default: 0,
        });
        if !sorts.is_empty() {
            out.push(Filter::Select {
                name: intl.sort.to_owned(),
                values: sorts.iter().map(|(_, label)| (*label).to_owned()).collect(),
                default: 0,
            });
        }
        if !genres.is_empty() {
            out.push(Filter::Select {
                name: intl.genre.to_owned(),
                values: genres.iter().map(|(_, label)| label.clone()).collect(),
                default: 0,
            });
        }
    }
    if fetched_genres.is_none() {
        out.push(Filter::Separator {
            name: String::new(),
        });
        out.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
    }
    out
}

pub(crate) fn resolve_filters(
    site: &Site,
    fetched_genres: Option<&[(Option<String>, String)]>,
    changes: &[FilterChange],
) -> SelectedFilters {
    let statuses = status_list(site);
    let sorts = sort_list(site);
    let genres = effective_genres(site, fetched_genres);

    let mut status_idx: usize = 0;
    let mut sort_idx: usize = 0;
    let mut genre_idx: usize = 0;
    let mut website_idx: usize = 0;

    let (status_pos, sort_pos, genre_pos, website_pos) = if site.has_quirk(Quirk::NetTruyenViet) {
        let base = if genres.is_empty() { 2 } else { 3 };
        (
            Some(base + 2),
            Some(base + 1),
            (!genres.is_empty()).then_some(2),
            Some(base),
        )
    } else if site.has_quirk(Quirk::Raw18DetailsAndStatus) {
        (None, Some(0), (!genres.is_empty()).then_some(1), None)
    } else {
        (
            Some(0),
            (!sorts.is_empty()).then_some(1),
            (!genres.is_empty()).then_some(if sorts.is_empty() { 1 } else { 2 }),
            None,
        )
    };

    for change in changes {
        let Ok(pos) = usize::try_from(change.position) else {
            continue;
        };
        let Some(selected) = change.select_state.and_then(|v| usize::try_from(v).ok()) else {
            continue;
        };
        if Some(pos) == status_pos {
            status_idx = selected;
        } else if Some(pos) == sort_pos {
            sort_idx = selected;
        } else if Some(pos) == genre_pos {
            genre_idx = selected;
        } else if Some(pos) == website_pos {
            website_idx = selected;
        }
    }

    SelectedFilters {
        status: statuses
            .get(status_idx)
            .and_then(|(val, _)| val.map(str::to_owned)),
        sort: sorts
            .get(sort_idx)
            .and_then(|(val, _)| val.map(str::to_owned)),
        genre: genres.get(genre_idx).and_then(|(val, _)| val.clone()),
        website: NET_TRUYEN_VIET_WEBSITES
            .get(website_idx)
            .and_then(|(val, _)| val.map(str::to_owned)),
    }
}
