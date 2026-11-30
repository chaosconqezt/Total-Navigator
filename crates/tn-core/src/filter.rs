//! Быстрый фильтр: подстрока без учёта регистра и маски TC (`*.rs;*.md`).
//!
//! Одна функция на всё: и «быстрый фильтр» по подстроке, и пресеты из меню
//! «Вид», и список исключений. Если в запросе есть `*` или `?`, строка считается
//! маской (как в TC), а `;` разделяет несколько масок; иначе — подстрока.

/// Пустой запрос пропускает всё.
pub fn matches(display: &str, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    if query.contains('*') || query.contains('?') {
        return query
            .split(';')
            .map(str::trim)
            .filter(|mask| !mask.is_empty())
            .any(|mask| glob(display, mask));
    }
    display.to_lowercase().contains(&query.to_lowercase())
}

/// Маска без учёта регистра: `*` — любая строка, `?` — один символ.
fn glob(display: &str, mask: &str) -> bool {
    let name: Vec<char> = display.to_lowercase().chars().collect();
    let pattern: Vec<char> = mask.to_lowercase().chars().collect();
    let (mut n, mut p) = (0usize, 0usize);
    let (mut star, mut resume) = (None::<usize>, 0usize);
    while n < name.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == name[n]) {
            n += 1;
            p += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            resume = n;
            p += 1;
        } else if let Some(star_index) = star {
            p = star_index + 1;
            resume += 1;
            n = resume;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_query_is_a_substring() {
        assert!(matches("report.txt", "rep"));
        assert!(matches("Report.TXT", "report"), "регистр не важен");
        assert!(!matches("report.txt", "word"));
    }

    #[test]
    fn masks_work_like_total_commander() {
        assert!(matches("photo.png", "*.png"));
        assert!(matches("photo.png", "*.png;*.jpg"), "маски через `;`");
        assert!(matches("note.txt", "*.jpg;*.txt"), "вторая маска тоже");
        assert!(!matches("note.txt", "*.png"));
        assert!(matches("a1.txt", "a?.txt"), "`?` — один символ");
        assert!(!matches("a12.txt", "a?.txt"));
        assert!(matches("draft.txt~", "*~"), "маска из одного хвоста");
        assert!(!matches("draft.txt", "*~"));
    }

    #[test]
    fn an_empty_query_lets_everything_through() {
        assert!(matches("anything", ""));
    }
}
