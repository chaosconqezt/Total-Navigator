//! Быстрый фильтр: подстрока без учёта регистра и маски TC (`*.rs;*.md`).
//!
//! Одна функция на всё: и «быстрый фильтр» по подстроке, и пресеты из меню
//! «Вид», и список исключений. Если в запросе есть `*` или `?`, строка считается
//! маской (как в TC), а `;` разделяет несколько масок; иначе — подстрока.
//! Запрос разбирается один раз в `PreparedFilter`: проход по строкам не должен
//! готовить его заново на каждую строку.

/// Запрос, подготовленный один раз на проход по строкам.
///
/// Разбор запроса (нижний регистр подстроки, маски посимвольно) от строки не
/// зависит: на пересборке списка из сотен тысяч имён он не должен повторяться
/// на каждую строку, поэтому живёт здесь, а свободная `matches` — тонкая
/// обёртка для одиночных проверок.
pub struct PreparedFilter {
    prepared: Prepared,
}

enum Prepared {
    /// Пустой запрос пропускает всё.
    All,
    /// Подстрока уже в нижнем регистре.
    Substring(String),
    /// Маски уже в нижнем регистре и посимвольно.
    Masks(Vec<Vec<char>>),
}

impl PreparedFilter {
    pub fn new(query: &str) -> Self {
        if query.is_empty() {
            return Self {
                prepared: Prepared::All,
            };
        }
        if query.contains('*') || query.contains('?') {
            let masks = query
                .split(';')
                .map(str::trim)
                .filter(|mask| !mask.is_empty())
                .map(|mask| mask.to_lowercase().chars().collect())
                .collect();
            return Self {
                prepared: Prepared::Masks(masks),
            };
        }
        Self {
            prepared: Prepared::Substring(query.to_lowercase()),
        }
    }

    pub fn matches(&self, display: &str) -> bool {
        match &self.prepared {
            Prepared::All => true,
            Prepared::Substring(needle) => display.to_lowercase().contains(needle),
            Prepared::Masks(masks) => {
                let name: Vec<char> = display.to_lowercase().chars().collect();
                masks.iter().any(|mask| glob(&name, mask))
            }
        }
    }
}

/// Пустой запрос пропускает всё.
pub fn matches(display: &str, query: &str) -> bool {
    PreparedFilter::new(query).matches(display)
}

/// Маска без учёта регистра: `*` — любая строка, `?` — один символ.
/// Оба аргумента уже в нижнем регистре и посимвольно (готовит вызывающий).
fn glob(name: &[char], pattern: &[char]) -> bool {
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
