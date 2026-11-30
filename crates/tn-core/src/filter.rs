//! Быстрый фильтр: подстрока без учёта регистра.

/// Пустой запрос пропускает всё.
pub fn matches(display: &str, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    display.to_lowercase().contains(&query.to_lowercase())
}
