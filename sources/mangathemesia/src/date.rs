use chrono::{Local, NaiveDate, TimeZone};

const EN: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

const AR: [&str; 12] = [
    "يناير",
    "فبراير",
    "مارس",
    "أبريل",
    "مايو",
    "يونيو",
    "يوليو",
    "أغسطس",
    "سبتمبر",
    "أكتوبر",
    "نوفمبر",
    "ديسمبر",
];

const TR: [&str; 12] = [
    "Ocak", "Şubat", "Mart", "Nisan", "Mayıs", "Haziran", "Temmuz", "Ağustos", "Eylül", "Ekim",
    "Kasım", "Aralık",
];

const TH: [&str; 12] = [
    "มกราคม",
    "กุมภาพันธ์",
    "มีนาคม",
    "เมษายน",
    "พฤษภาคม",
    "มิถุนายน",
    "กรกฎาคม",
    "สิงหาคม",
    "กันยายน",
    "ตุลาคม",
    "พฤศจิกายน",
    "ธันวาคม",
];

const ID: [&str; 12] = [
    "Januari",
    "Februari",
    "Maret",
    "April",
    "Mei",
    "Juni",
    "Juli",
    "Agustus",
    "September",
    "Oktober",
    "November",
    "Desember",
];

const ES: [&str; 12] = [
    "enero",
    "febrero",
    "marzo",
    "abril",
    "mayo",
    "junio",
    "julio",
    "agosto",
    "septiembre",
    "octubre",
    "noviembre",
    "diciembre",
];

const FR: [&str; 12] = [
    "janvier",
    "février",
    "mars",
    "avril",
    "mai",
    "juin",
    "juillet",
    "août",
    "septembre",
    "octobre",
    "novembre",
    "décembre",
];

const PT: [&str; 12] = [
    "janeiro",
    "fevereiro",
    "março",
    "abril",
    "maio",
    "junho",
    "julho",
    "agosto",
    "setembro",
    "outubro",
    "novembro",
    "dezembro",
];

const CS: [&str; 12] = [
    "ledna",
    "února",
    "března",
    "dubna",
    "května",
    "června",
    "července",
    "srpna",
    "září",
    "října",
    "listopadu",
    "prosince",
];

const IT: [&str; 12] = [
    "gennaio",
    "febbraio",
    "marzo",
    "aprile",
    "maggio",
    "giugno",
    "luglio",
    "agosto",
    "settembre",
    "ottobre",
    "novembre",
    "dicembre",
];

fn months(lang: &str) -> [&'static str; 12] {
    match lang {
        "ar" => AR,
        "tr" => TR,
        "th" => TH,
        "id" => ID,
        "es" => ES,
        "fr" => FR,
        "pt" | "pt-BR" => PT,
        "cs" => CS,
        "it" => IT,
        _ => EN,
    }
}

pub(crate) fn parse_date(value: &str, pattern: &str, lang: &str) -> i64 {
    parse_day(value, pattern, lang)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|date| Local.from_local_datetime(&date).earliest())
        .map_or(0, |date| date.timestamp_millis())
}

fn parse_day(value: &str, pattern: &str, lang: &str) -> Option<NaiveDate> {
    let fmt = match pattern {
        "MMMM d, yyyy" => "%B %d, %Y",
        "MMMM d yyyy" => "%B %d %Y",
        "dd/MM/yyyy" => "%d/%m/%Y",
        "dd.MM.yyyy" => "%d.%m.%Y",
        "MM/dd/yyyy" => "%m/%d/%Y",
        "yyyy/MM/dd" => "%Y/%m/%d",
        "yyyy.dd.MM" => "%Y.%d.%m",
        "yyyy-MM-dd" => "%Y-%m-%d",
        "d MMMM yyyy" => "%d %B %Y",
        "d MMMM, yyyy" => "%d %B, %Y",
        "d. MMMM yyyy" => "%d. %B %Y",
        "d 'de' MMMM 'de' yyyy" => "%d de %B de %Y",
        "dd MMM yyyy" => "%d %b %Y",
        _ => return None,
    };
    if fmt.contains("%B") {
        let value = value.to_lowercase();
        for (localized, english) in months(lang).into_iter().zip(EN) {
            if value.contains(&localized.to_lowercase()) {
                let normalized = value.replacen(&localized.to_lowercase(), english, 1);
                if let Ok(date) = NaiveDate::parse_from_str(&normalized, fmt) {
                    return Some(date);
                }
            }
        }
    }
    NaiveDate::parse_from_str(value, fmt).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_localized_and_english_months() {
        assert_eq!(
            parse_day("Şubat 22, 2024", "MMMM d, yyyy", "tr"),
            NaiveDate::from_ymd_opt(2024, 2, 22)
        );
        assert_eq!(
            parse_day("نوفمبر 3, 2026", "MMMM d, yyyy", "ar"),
            NaiveDate::from_ymd_opt(2026, 11, 3)
        );
        assert_eq!(
            parse_day("November 3, 2026", "MMMM d, yyyy", "ar"),
            NaiveDate::from_ymd_opt(2026, 11, 3)
        );
        assert_eq!(
            parse_day("3 de noviembre de 2026", "d 'de' MMMM 'de' yyyy", "es"),
            NaiveDate::from_ymd_opt(2026, 11, 3)
        );
    }
}
