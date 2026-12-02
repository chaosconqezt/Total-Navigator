//! Как программа называет размер: `512 Б`, `243 Кб`, `1.2 Мб`, `12.3 Гб`.
//!
//! Одно правило на всё приложение: панель, сводка, быстрый просмотр, диалоги, `state`,
//! подвал просмотра. До него было три копии, и один файл читался двумя числами.
//! Разделитель — точка (значение попадает в протокол, где запятая спорит с полями);
//! единицы русские (`Кб`), как в TC: это подпись для человека, а не единица СИ.

/// Размер для подписи: `512 Б`, `12 Кб`, `3.4 Мб`, `12.3 Гб`.
pub fn size_text(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    let value = bytes as f64;
    if bytes < 1024 {
        return format!("{bytes} Б");
    }
    if value < KIB * KIB {
        return format!("{:.0} Кб", value / KIB);
    }
    if value < KIB * KIB * KIB {
        return format!("{:.1} Мб", value / (KIB * KIB));
    }
    format!("{:.1} Гб", value / (KIB * KIB * KIB))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_number_is_named_the_same_way_everywhere() {
        assert_eq!(size_text(0), "0 Б");
        assert_eq!(size_text(1023), "1023 Б", "байты не округляются");
        assert_eq!(size_text(1024), "1 Кб");
        assert_eq!(size_text(1536), "2 Кб", "килобайты — без дробей");
        assert_eq!(size_text(1_500_000), "1.4 Мб");
        assert_eq!(size_text(12_300_000_000), "11.5 Гб");
        // Ни «KiB», ни запятой: подпись одна на окно и на протокол.
        assert!(!size_text(2048).contains("KiB"));
        assert!(!size_text(1_500_000).contains(','));
    }
}
