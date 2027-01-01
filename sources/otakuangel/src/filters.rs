use chrono::{DateTime, Datelike};
use ext_common::api::{Filter, FilterChange, TriState};

const STATUS: [(&str, &str); 4] = [
    ("Devam Ediyor", "ongoing"),
    ("Tamamlandı", "completed"),
    ("Ara Verildi", "hiatus"),
    ("İptal Edildi", "cancelled"),
];

fn years(now: i64) -> impl Iterator<Item = String> {
    let year = DateTime::from_timestamp_millis(now).map_or(1970, |date| date.year());
    (1990..=year).rev().map(|year| year.to_string())
}

fn group(name: &str, labels: impl IntoIterator<Item = String>) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: labels
            .into_iter()
            .map(|name| Filter::TriState {
                name,
                default: TriState::Ignore,
            })
            .collect(),
    }
}

pub(crate) fn definitions(now: i64) -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "Seçilen etiketlerin hepsi aranır; durumlardan ve yıllardan biri yeterlidir."
                .to_owned(),
        },
        group("Etiketler", TAGS.iter().map(|tag| (*tag).to_owned())),
        group("Durum", STATUS.iter().map(|(label, _)| (*label).to_owned())),
        group("Yayın Yılı", years(now)),
    ]
}

pub(crate) fn parameters(changes: &[FilterChange], now: i64) -> Vec<(&'static str, String)> {
    let options = [
        (
            "kategori",
            TAGS.iter().map(|tag| (*tag).to_owned()).collect::<Vec<_>>(),
        ),
        (
            "durum",
            STATUS
                .iter()
                .map(|(_, value)| (*value).to_owned())
                .collect(),
        ),
        ("yil", years(now).collect()),
    ];
    [1, 2, 3]
        .into_iter()
        .zip(options)
        .filter_map(|(position, (param, values))| {
            parameter(changes, position, &values).map(|value| (param, value))
        })
        .collect()
}

fn parameter(changes: &[FilterChange], position: i32, values: &[String]) -> Option<String> {
    let mut states = vec![TriState::Ignore; values.len()];
    for change in changes.iter().filter(|change| change.position == position) {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(state) = inner.tri_state
            && let Some(slot) = usize::try_from(inner.position)
                .ok()
                .and_then(|index| states.get_mut(index))
        {
            *slot = state;
        }
    }
    let mut included = Vec::new();
    let mut excluded = Vec::new();
    for (value, state) in values.iter().zip(states) {
        match state {
            TriState::Ignore => {}
            TriState::Include => included.push(value.as_str()),
            TriState::Exclude => excluded.push(value.as_str()),
        }
    }
    if excluded.is_empty() {
        (!included.is_empty()).then(|| included.join(","))
    } else {
        Some(format!("{}|{}", included.join(","), excluded.join(",")))
    }
}

const TAGS: &[&str] = &[
    "Aksiyon",
    "Brocon",
    "Bilim Kurgu",
    "Dövüş Sanatları",
    "Dram",
    "Doğaüstü",
    "Ecchi",
    "Fantastik",
    "Game",
    "Gerilim",
    "Gizem",
    "Gyaru",
    "Harem",
    "Hayalet",
    "Karanlık Fantazi",
    "Komedi",
    "Korku",
    "Loli",
    "Shotacon",
    "Macera",
    "Mecha",
    "Ninja",
    "Parodi",
    "Polisiye",
    "Psikoloji",
    "Romantizm",
    "Savaş",
    "Büyü",
    "Sihirli Kız",
    "Siscon",
    "Spor",
    "Süper Güçler",
    "Süper Kahramanlar",
    "Şeytan",
    "Trajedi",
    "Ters harem",
    "Uzaylı",
    "Western",
    "Wuxia",
    "Xianxia",
    "Xuanhuan",
    "Vampir",
    "Villianes",
    "Yaşamdan Kesitler",
    "Yaratık",
    "Zaman Yolculuğu",
    "Zombi",
    "4-Koma",
    "Doujinshi",
    "Game Adaptation",
    "Manga",
    "Manhua",
    "Manhwa",
    "Oneshot",
    "Webtoon",
    "Askeri",
    "Felsefi",
    "Hayatta Kalma",
    "Hayvanlar",
    "İnanç",
    "İntikam",
    "Isekai",
    "Mahkeme",
    "Dedektiflik",
    "Mitoloji",
    "Modern",
    "Orta Çağ",
    "Müzik",
    "Okul Hayatı",
    "Kıyamet Sonrası",
    "Köy",
    "Reenkarnasyon",
    "Sanat",
    "Suç",
    "Mafya",
    "Tarihsel",
    "Teknoloji",
    "Tıp",
    "VR / Oyun İçi Dünya",
    "Uzay",
    "Yemek",
    "İnsan dışı",
    "Josei",
    "Kodomo",
    "Seinen",
    "Shoujo",
    "Shounen",
    "Yaoi",
    "Yuri",
    "Bara",
    "Futa",
    "Şiddet",
    "Aşırı Şiddet",
    "Crossdressing",
    "Gender Bender",
    "Hentai",
    "Kan",
    "NTR",
    "Netori",
    "Smut",
    "Tentacle",
    "Trap",
    "Tsundere",
    "Yandere",
    "Yetişkin",
    "AI Çeviri",
];
