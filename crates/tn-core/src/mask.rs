//! Маски имён для отметок: `*.rs`, `*`, `report?.txt`, несколько через `;`.
//!
//! Маска — не регулярное выражение и не подстрока: `*` и `?` значат ровно то же,
//! что в TC, а разделитель `;` позволяет писать `*.txt;*.md`.

/// Набор масок с совпадением без учёта регистра (как в TC).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaskSet {
    masks: Vec<String>,
}

impl MaskSet {
    pub fn parse(text: &str) -> Self {
        let masks = text
            .split(';')
            .map(str::trim)
            .filter(|mask| !mask.is_empty())
            .map(str::to_lowercase)
            .collect();
        Self { masks }
    }

    pub fn is_empty(&self) -> bool {
        self.masks.is_empty()
    }

    /// Пустая маска не совпадает ни с чем: «отметить по пустой строке» — это ошибка
    /// ввода, а не «отметить всё».
    pub fn matches(&self, name: &str) -> bool {
        if self.masks.is_empty() {
            return false;
        }
        let name = name.to_lowercase();
        self.masks.iter().any(|mask| wildcard_match(mask, &name))
    }
}

/// `*` — любая последовательность (включая пустую), `?` — ровно один символ.
fn wildcard_match(mask: &str, name: &str) -> bool {
    let pattern: Vec<char> = mask.chars().collect();
    let text: Vec<char> = name.chars().collect();

    let (mut p, mut t) = (0usize, 0usize);
    // Точка возврата: последняя звёздочка и позиция в имени, где она сработала.
    let mut star: Option<usize> = None;
    let mut star_text = 0usize;

    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            star_text = t;
            p += 1;
        } else if let Some(star_pos) = star {
            p = star_pos + 1;
            star_text += 1;
            t = star_text;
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
    fn star_and_question_behave_like_tc() {
        let set = MaskSet::parse("*.rs");
        assert!(set.matches("main.rs"));
        assert!(set.matches("MAIN.RS"), "маска не учитывает регистр");
        assert!(!set.matches("main.rss"));
        assert!(!set.matches("rs"));

        let set = MaskSet::parse("*");
        assert!(set.matches("anything"));

        let set = MaskSet::parse("report?.txt");
        assert!(set.matches("report1.txt"));
        assert!(!set.matches("report10.txt"));
        assert!(!set.matches("report.txt"));
    }

    #[test]
    fn several_masks_are_joined_by_semicolon() {
        let set = MaskSet::parse("*.txt; *.md;;");
        assert!(set.matches("notes.txt"));
        assert!(set.matches("readme.md"));
        assert!(!set.matches("photo.png"));
        assert_eq!(set, MaskSet::parse("*.TXT;*.MD"));
    }

    #[test]
    fn empty_mask_matches_nothing() {
        assert!(!MaskSet::parse("").matches("anything"));
        assert!(MaskSet::parse(" ").is_empty());
    }
}
