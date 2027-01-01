pub(crate) struct Texts {
    pub chapter_expired: &'static str,
    pub image_quality: &'static str,
    pub image_quality_high: &'static str,
    pub image_quality_medium: &'static str,
    pub image_quality_low: &'static str,
    pub not_available: &'static str,
    pub split_double_pages: &'static str,
    pub split_double_pages_summary: &'static str,
    pub subtitle_only: &'static str,
    pub subtitle_only_summary: &'static str,
    pub title_removed: &'static str,
    pub unknown_error: &'static str,
}

static EN: Texts = Texts {
    chapter_expired: "The chapter reading period has expired.",
    image_quality: "Image quality",
    image_quality_high: "High",
    image_quality_medium: "Medium",
    image_quality_low: "Low",
    not_available: "Title not available in this language.",
    split_double_pages: "Split double pages",
    split_double_pages_summary: "Only a few titles supports disabling this setting.",
    subtitle_only: "Show subtitle only",
    subtitle_only_summary: "Removes the redundant chapter number from the chapter name.",
    title_removed: "This title was removed from the MANGA Plus catalogue.",
    unknown_error: "An unknown error happened.",
};

static PT_BR: Texts = Texts {
    chapter_expired: "O período de leitura do capítulo expirou.",
    image_quality: "Qualidade da imagem",
    image_quality_high: "Alta",
    image_quality_medium: "Média",
    image_quality_low: "Baixa",
    not_available: "Título não disponível neste idioma.",
    split_double_pages: "Dividir as páginas duplas",
    split_double_pages_summary: "Somente poucos títulos suportam a desativação desta configuração.",
    subtitle_only: "Show subtitle only",
    subtitle_only_summary: "Removes the redundant chapter number from the chapter name.",
    title_removed: "Este título foi removido do catálogo do MANGA Plus.",
    unknown_error: "Um erro desconhecido ocorreu.",
};

static VI: Texts = Texts {
    chapter_expired: "Đã hết thời gian đọc chương này.",
    image_quality: "Chất lượng ảnh",
    image_quality_high: "Cao",
    image_quality_medium: "Vừa",
    image_quality_low: "Thấp",
    not_available: "Truyện không có sẵn ở ngôn ngữ này.",
    split_double_pages: "Tách trang đôi",
    split_double_pages_summary: "Chỉ một số truyện hỗ trợ không tách trang đôi.",
    subtitle_only: "Show subtitle only",
    subtitle_only_summary: "Removes the redundant chapter number from the chapter name.",
    title_removed: "Truyện này đã bị gỡ khỏi MANGA Plus.",
    unknown_error: "Đã xảy ra lỗi không xác định.",
};

pub(crate) fn texts(lang: &str) -> &'static Texts {
    match lang {
        "pt-BR" => &PT_BR,
        "vi" => &VI,
        _ => &EN,
    }
}

pub(crate) fn filter_hint(lang: &str) -> &'static str {
    match lang {
        "de" => "Tippe auf „Zurücksetzen“, um die Filter zu laden",
        "es" => "Pulse 'Restablecer' para cargar los filtros",
        "pt-BR" => "Toque em 'Redefinir' para carregar os filtros",
        "ru" => "Нажмите «Сбросить», чтобы загрузить фильтры",
        _ => "Tap 'Reset' to load filters",
    }
}

#[cfg(test)]
mod tests {
    use super::{filter_hint, texts};

    #[test]
    fn missing_translations_fall_back_to_english() {
        assert_eq!(texts("pt-BR").subtitle_only, "Show subtitle only");
        assert_eq!(texts("pt-BR").image_quality, "Qualidade da imagem");
        assert_eq!(texts("de").image_quality, "Image quality");
    }

    #[test]
    fn filter_hints_follow_the_core_translations() {
        assert_eq!(
            filter_hint("ru"),
            "Нажмите «Сбросить», чтобы загрузить фильтры"
        );
        assert_eq!(filter_hint("fr"), "Tap 'Reset' to load filters");
    }
}
