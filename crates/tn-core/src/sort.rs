//! Сортировка по доктрине (`docs/ARCHITECTURE.md` §4a): правила, которые легко
//! потерять — «папки первыми» есть группировка по виду строки, а не поле сортировки;
//! «без сортировки» — порядок обнаружения каталога; расширение — по последнему
//! суффиксу (точечные файлы расширения не имеют); отсутствующие времена уходят в
//! конец при любом направлении; натуральный порядок сравнивает числовые куски по величине.

use std::cmp::Ordering;

use crate::entry::FileEntry;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Extension,
    Type,
    Size,
    Modified,
    Created,
    Unsorted,
}

impl SortKey {
    pub const ALL: [SortKey; 7] = [
        SortKey::Name,
        SortKey::Extension,
        SortKey::Type,
        SortKey::Size,
        SortKey::Modified,
        SortKey::Created,
        SortKey::Unsorted,
    ];

    pub fn id(self) -> &'static str {
        match self {
            SortKey::Name => "name",
            SortKey::Extension => "ext",
            SortKey::Type => "type",
            SortKey::Size => "size",
            SortKey::Modified => "mtime",
            SortKey::Created => "ctime",
            SortKey::Unsorted => "none",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|key| key.id() == id)
    }

    /// Для «без сортировки» направление и сравнение имён недоступны.
    pub fn has_direction(self) -> bool {
        self != SortKey::Unsorted
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameOrder {
    Natural,
    Alphabetic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SortSpec {
    pub key: SortKey,
    pub ascending: bool,
    pub name_order: NameOrder,
    pub case_sensitive: bool,
}

impl Default for SortSpec {
    /// Умолчание — как в TC: по имени, по возрастанию, алфавитно и без учёта регистра.
    /// Натуральный порядок — выбор пользователя, он сохраняется вместе с сортировкой папки.
    fn default() -> Self {
        Self {
            key: SortKey::Name,
            ascending: true,
            name_order: NameOrder::Alphabetic,
            case_sensitive: false,
        }
    }
}

impl SortSpec {
    pub fn with_key(mut self, key: SortKey) -> Self {
        self.key = key;
        self
    }

    pub fn reversed(mut self) -> Self {
        self.ascending = !self.ascending;
        self
    }
}

/// Расширение по последнему суффиксу: `archive.tar.gz` → `gz`.
/// Точечные файлы (`.gitignore`) и имена без суффикса расширения не имеют.
pub fn extension_of(display: &str) -> Option<&str> {
    let dot = display.rfind('.')?;
    if dot == 0 || dot + 1 == display.len() {
        return None;
    }
    Some(&display[dot + 1..])
}

/// Натуральное сравнение: числовые куски — по величине, остальное — по символам.
/// Числа сравниваются по значимым цифрам без целого: кусок длиннее `u128`
/// не насыщается в «равенство», а `02` против `2` различает первое же
/// расхождение длины записи (короче — меньше), если остальное равно.
pub fn natural_cmp(a: &str, b: &str, case_sensitive: bool) -> Ordering {
    let mut left = a.chars().peekable();
    let mut right = b.chars().peekable();
    let mut zero_tiebreak: Option<Ordering> = None;

    loop {
        match (left.peek().copied(), right.peek().copied()) {
            (None, None) => return zero_tiebreak.unwrap_or(Ordering::Equal),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(lc), Some(rc)) => {
                if lc.is_ascii_digit() && rc.is_ascii_digit() {
                    let lrun = take_digit_run(&mut left);
                    let rrun = take_digit_run(&mut right);
                    match cmp_digit_runs(&lrun, &rrun) {
                        Ordering::Equal => {
                            if zero_tiebreak.is_none() && lrun.len() != rrun.len() {
                                zero_tiebreak = Some(lrun.len().cmp(&rrun.len()));
                            }
                            continue;
                        }
                        other => return other,
                    }
                }
                left.next();
                right.next();
                let (la, ra) = (fold(lc, case_sensitive), fold(rc, case_sensitive));
                match la.cmp(&ra) {
                    Ordering::Equal => continue,
                    other => return other,
                }
            }
        }
    }
}

fn take_digit_run(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut run = String::new();
    while let Some(c) = chars.peek().copied() {
        if !c.is_ascii_digit() {
            break;
        }
        chars.next();
        run.push(c);
    }
    run
}

/// Величина числового куска без целого: сначала длина значимой части
/// (после ведущих нулей), затем сами цифры по порядку.
fn cmp_digit_runs(a: &str, b: &str) -> Ordering {
    let significant_a = a.trim_start_matches('0');
    let significant_b = b.trim_start_matches('0');
    match significant_a.len().cmp(&significant_b.len()) {
        Ordering::Equal => significant_a.cmp(significant_b),
        other => other,
    }
}

fn fold(c: char, case_sensitive: bool) -> char {
    if case_sensitive {
        c
    } else {
        c.to_lowercase().next().unwrap_or(c)
    }
}

fn cmp_text(a: &str, b: &str, spec: &SortSpec) -> Ordering {
    match spec.name_order {
        NameOrder::Natural => natural_cmp(a, b, spec.case_sensitive),
        NameOrder::Alphabetic => {
            let (la, lb) = if spec.case_sensitive {
                (a.to_string(), b.to_string())
            } else {
                (a.to_lowercase(), b.to_lowercase())
            };
            la.cmp(&lb)
        }
    }
}

fn cmp_optional_time(
    a: Option<std::time::SystemTime>,
    b: Option<std::time::SystemTime>,
) -> Ordering {
    match (a, b) {
        (Some(x), Some(y)) => x.cmp(&y),
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (None, None) => Ordering::Equal,
    }
}

/// Сравнение двух строк панели с учётом группировки «папки первыми».
pub fn compare_entries(a: &FileEntry, b: &FileEntry, spec: &SortSpec) -> Ordering {
    let group = a.kind().cmp(&b.kind());
    if group != Ordering::Equal {
        return group;
    }
    if spec.key == SortKey::Unsorted {
        return Ordering::Equal;
    }

    // Отсутствующее время — всегда в конце списка: направление сортировки
    // не должно выносить «нет данных» наверх.
    if matches!(spec.key, SortKey::Modified | SortKey::Created) {
        let time_of = |entry: &FileEntry| {
            if spec.key == SortKey::Modified {
                entry.modified()
            } else {
                entry.created()
            }
        };
        match (time_of(a), time_of(b)) {
            (None, Some(_)) => return Ordering::Greater,
            (Some(_), None) => return Ordering::Less,
            _ => {}
        }
    }

    let key_order = match spec.key {
        SortKey::Name => cmp_text(a.display(), b.display(), spec),
        SortKey::Extension => {
            let ea = extension_of(a.display()).unwrap_or("");
            let eb = extension_of(b.display()).unwrap_or("");
            cmp_text(ea, eb, spec)
        }
        SortKey::Type => {
            let sa = a.is_dir();
            let sb = b.is_dir();
            sa.cmp(&sb).then_with(|| {
                let ea = extension_of(a.display()).unwrap_or("");
                let eb = extension_of(b.display()).unwrap_or("");
                cmp_text(ea, eb, spec)
            })
        }
        SortKey::Size => a.size().cmp(&b.size()),
        SortKey::Modified => cmp_optional_time(a.modified(), b.modified()),
        SortKey::Created => cmp_optional_time(a.created(), b.created()),
        SortKey::Unsorted => Ordering::Equal,
    };

    let directed = if spec.ascending {
        key_order
    } else {
        key_order.reverse()
    };
    if directed != Ordering::Equal {
        return directed;
    }
    // Ничьи разбиваются по имени, чтобы порядок не зависел от порядка чтения каталога.
    cmp_text(a.display(), b.display(), spec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::EntryKind;
    use std::path::PathBuf;

    fn entry(name: &str, size: u64) -> FileEntry {
        FileEntry::new(PathBuf::from(name), EntryKind::File, size, None, None)
    }

    #[test]
    fn alphabetic_order_ignores_case_and_keeps_the_alphabet() {
        let spec = SortSpec { name_order: NameOrder::Alphabetic, ..SortSpec::default() };
        assert_eq!(cmp_text("Бета", "альфа", &spec), Ordering::Greater, "регистр не мешает");
        assert_eq!(cmp_text("alpha", "Beta", &spec), Ordering::Less);
        assert_eq!(cmp_text("имя", "имя", &spec), Ordering::Equal);
        assert_eq!(cmp_text("Ёлка", "ёлка", &spec), Ordering::Equal, "ё и Ё — одно имя");
        let strict = SortSpec { case_sensitive: true, ..spec };
        assert_eq!(cmp_text("Бета", "альфа", &strict), Ordering::Less, "с регистром — по кодам");
    }

    #[test]
    fn natural_order_compares_numbers_by_value() {
        assert_eq!(
            natural_cmp("file9", "file10", true),
            Ordering::Less,
            "натуральный порядок: 9 раньше 10"
        );
        assert_eq!(natural_cmp("a2b", "a10b", true), Ordering::Less);
    }

    #[test]
    fn natural_order_handles_numbers_beyond_u128_and_leading_zeroes() {
        use std::cmp::Ordering;
        // Оба числа длиннее u128 и различаются последней цифрой: насыщение
        // в целое делало их равными и порядок отдавало порядку обнаружения.
        let low = format!("f{}0", "9".repeat(40));
        let high = format!("f{}1", "9".repeat(40));
        assert_eq!(natural_cmp(&low, &high, true), Ordering::Less);
        assert_eq!(natural_cmp(&high, &low, true), Ordering::Greater);
        // Ведущие нули: числа равны — решает длина записи, короче меньше.
        assert_eq!(natural_cmp("a2", "a02", true), Ordering::Less);
        assert_eq!(natural_cmp("a02", "a002", true), Ordering::Less);
        assert_eq!(natural_cmp("a02", "a02", true), Ordering::Equal);
        // Различие нулей не перекрывает более позднее настоящее различие.
        assert_eq!(natural_cmp("a02b", "a2c", true), Ordering::Less);
        assert_eq!(natural_cmp("a2c", "a02b", true), Ordering::Greater);
        // Нули целиком: 0 против 00 — то же правило длины.
        assert_eq!(natural_cmp("x0", "x00", true), Ordering::Less);
    }

    #[test]
    fn alphabetic_order_puts_10_before_9() {
        let spec = SortSpec {
            name_order: NameOrder::Alphabetic,
            ..SortSpec::default()
        };
        assert_eq!(cmp_text("file10", "file9", &spec), Ordering::Less);
    }

    #[test]
    fn extension_uses_last_suffix_and_dotfiles_have_none() {
        assert_eq!(extension_of("archive.tar.gz"), Some("gz"));
        assert_eq!(extension_of(".gitignore"), None);
        assert_eq!(extension_of("README"), None);
        assert_eq!(extension_of("trailing."), None);
    }

    #[test]
    fn folders_go_first_regardless_of_direction() {
        let dir = FileEntry::new(PathBuf::from("zzz"), EntryKind::Dir, 0, None, None);
        let file = entry("aaa", 0);
        let spec = SortSpec {
            ascending: false,
            ..SortSpec::default()
        };
        assert_eq!(compare_entries(&dir, &file, &spec), Ordering::Less);
    }

    #[test]
    fn unsorted_keeps_discovery_order() {
        let spec = SortSpec {
            key: SortKey::Unsorted,
            ..SortSpec::default()
        };
        assert_eq!(compare_entries(&entry("b", 0), &entry("a", 0), &spec), Ordering::Equal);
    }

    #[test]
    fn missing_times_are_last_in_any_direction() {
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(10);
        let with_time = FileEntry::new(
            PathBuf::from("a"),
            EntryKind::File,
            0,
            Some(old),
            None,
        );
        let without = entry("b", 0);
        let up = SortSpec {
            key: SortKey::Modified,
            ..SortSpec::default()
        };
        let down = up.reversed();
        assert_eq!(compare_entries(&with_time, &without, &up), Ordering::Less);
        assert_eq!(
            compare_entries(&with_time, &without, &down),
            Ordering::Less,
            "без времени — в конце при любом направлении"
        );
    }
}
