//! Массовое переименование: правило, превью и проверка коллизий.
//!
//! Модель чистая: имена выбранных элементов и уже прочитанный список соседей
//! приходят снаружи. Поэтому диалог пересчитывает превью на каждое нажатие
//! клавиши, не обращаясь к диску из потока отрисовки.
//!
//! Правило работает только с именем в одном каталоге: расширение сохраняется,
//! меняется основа. Поиск-замена не учитывает регистр; смена только регистра
//! не считается изменением, потому что на Windows имена нечувствительны
//! к регистру.
//!
//! Перенос из первой версии (`fm-core/src/massrename.rs`): единственная правка —
//! проверка имени берётся из `crate::names` (`check_name`: правила места
//! назначения, инвариант I18), а не из `entry::validate_name`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::names::check_name;

/// Шаг счётчика: с какого числа начинать и сколько знаков резервировать.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Counter {
    pub start: u64,
    pub digits: usize,
}

/// Разбор поля счётчика: пустое поле выключает его.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CounterParse {
    Off,
    Value(Counter),
    Invalid,
}

/// Поле счётчика трактуется как число: ведущие нули задают ширину.
///
/// `01` — начать с 1 и печатать два знака, `1` — один знак, пустая строка —
/// счётчик выключен. Слишком длинная или нечисловая строка — ошибка.
pub fn parse_counter(text: &str) -> CounterParse {
    let text = text.trim();
    if text.is_empty() {
        return CounterParse::Off;
    }
    if text.len() > 9 || !text.chars().all(|character| character.is_ascii_digit()) {
        return CounterParse::Invalid;
    }
    match text.parse::<u64>() {
        Ok(start) => CounterParse::Value(Counter {
            start,
            digits: text.len(),
        }),
        Err(_) => CounterParse::Invalid,
    }
}

/// Правило, которое применяется к каждому выбранному имени.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RenameRule {
    pub prefix: String,
    pub suffix: String,
    pub find: String,
    pub replace: String,
    pub counter: Option<Counter>,
}

/// Один выбранный элемент: путь, текущее имя и тип.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenameSource {
    pub path: PathBuf,
    pub name: String,
    pub directory: bool,
}

/// Судьба одной строки плана.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenameStatus {
    /// Имя изменится и свободно.
    Change,
    /// Правило не меняет имя.
    Unchanged,
    /// Имя недопустимо для файловой системы.
    Invalid,
    /// Несколько строк плана дают одно имя.
    Duplicate,
    /// Имя уже занято другим элементом каталога.
    Taken,
}

/// Строка превью: было, стало и что мешает операции.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenamePlanItem {
    pub source: RenameSource,
    pub to: String,
    pub status: RenameStatus,
}

impl RenamePlanItem {
    pub fn is_change(&self) -> bool {
        self.status == RenameStatus::Change
    }
}

/// Готовый план: все строки превью и признак блокировки.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RenamePlan {
    pub items: Vec<RenamePlanItem>,
}

impl RenamePlan {
    /// Сколько имён реально изменится.
    pub fn changes(&self) -> usize {
        self.items.iter().filter(|item| item.is_change()).count()
    }

    /// Сколько строк мешают запуску: недопустимое имя, дубликат или занятое.
    pub fn blocked(&self) -> usize {
        self.items
            .iter()
            .filter(|item| {
                matches!(
                    item.status,
                    RenameStatus::Invalid | RenameStatus::Duplicate | RenameStatus::Taken
                )
            })
            .count()
    }

    pub fn is_blocked(&self) -> bool {
        self.blocked() > 0
    }

    /// Пары «источник → назначение» только для строк, которые меняются.
    pub fn pairs(&self) -> Vec<(PathBuf, PathBuf)> {
        self.items
            .iter()
            .filter(|item| item.is_change())
            .map(|item| {
                let parent = item
                    .source
                    .path
                    .parent()
                    .map(PathBuf::from)
                    .unwrap_or_default();
                (item.source.path.clone(), parent.join(&item.to))
            })
            .collect()
    }
}

/// Строит план по выбранным элементам и именам, которые уже есть в каталоге.
///
/// `existing` — имена всех соседей в нижнем регистре, включая сами выбранные
/// элементы и скрытые. Занятым считается имя другого элемента, даже если тот
/// тоже переименовывается: так план не зависит от порядка выполнения и не
/// требует временных имён.
pub fn plan(sources: &[RenameSource], existing: &HashSet<String>, rule: &RenameRule) -> RenamePlan {
    let mut items: Vec<RenamePlanItem> = sources
        .iter()
        .enumerate()
        .map(|(index, source)| {
            let to = renamed(source, rule, index);
            let status = if is_unchanged(&source.name, &to) {
                RenameStatus::Unchanged
            } else if check_name(&to).is_err() {
                RenameStatus::Invalid
            } else {
                RenameStatus::Change
            };
            RenamePlanItem {
                source: source.clone(),
                to,
                status,
            }
        })
        .collect();

    let mut counts: HashMap<String, usize> = HashMap::new();
    for item in items.iter().filter(|item| item.is_change()) {
        *counts.entry(item.to.to_lowercase()).or_default() += 1;
    }

    for item in &mut items {
        if !item.is_change() {
            continue;
        }
        let lower = item.to.to_lowercase();
        item.status = if counts.get(&lower).copied().unwrap_or_default() > 1 {
            RenameStatus::Duplicate
        } else if existing.contains(&lower) {
            RenameStatus::Taken
        } else {
            RenameStatus::Change
        };
    }

    RenamePlan { items }
}

/// Имя не меняется, если совпадает целиком или отличается только регистром.
fn is_unchanged(from: &str, to: &str) -> bool {
    from == to || from.to_lowercase() == to.to_lowercase()
}

/// Применяет правило к одному имени, сохраняя расширение файла.
fn renamed(source: &RenameSource, rule: &RenameRule, index: usize) -> String {
    let (stem, extension) = split_name(&source.name, source.directory);
    let stem = replace_ignore_case(&stem, &rule.find, &rule.replace);

    let mut name = String::with_capacity(
        rule.prefix.len() + stem.len() + rule.suffix.len() + extension.len() + 8,
    );
    name.push_str(&rule.prefix);
    name.push_str(&stem);
    name.push_str(&rule.suffix);
    if let Some(counter) = rule.counter {
        let value = counter.start.saturating_add(index as u64);
        name.push_str(&format!("{:0width$}", value, width = counter.digits.max(1)));
    }
    name.push_str(&extension);
    name
}

/// Разделяет имя на основу и расширение с точкой; у каталогов расширения нет.
fn split_name(name: &str, directory: bool) -> (String, String) {
    if directory {
        return (name.to_string(), String::new());
    }
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => {
            (stem.to_string(), format!(".{extension}"))
        }
        _ => (name.to_string(), String::new()),
    }
}

/// Заменяет все вхождения без учёта регистра, не ломая границы UTF-8.
fn replace_ignore_case(haystack: &str, needle: &str, replacement: &str) -> String {
    let needle = needle.to_lowercase();
    if needle.is_empty() {
        return haystack.to_string();
    }
    let needle_len = needle.chars().count();
    let characters: Vec<char> = haystack.chars().collect();
    let mut result = String::with_capacity(haystack.len());
    let mut index = 0;

    while index < characters.len() {
        let mut folded = String::new();
        let mut end = index;
        while end < characters.len() && folded.chars().count() < needle_len {
            folded.extend(characters[end].to_lowercase());
            end += 1;
        }
        if folded == needle {
            result.push_str(replacement);
            index = end;
        } else {
            result.push(characters[index]);
            index += 1;
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(name: &str) -> RenameSource {
        RenameSource {
            path: PathBuf::from("C:/files").join(name),
            name: name.to_string(),
            directory: false,
        }
    }

    fn directory(name: &str) -> RenameSource {
        RenameSource {
            directory: true,
            ..source(name)
        }
    }

    fn existing(names: &[&str]) -> HashSet<String> {
        names.iter().map(|name| name.to_lowercase()).collect()
    }

    #[test]
    fn prefix_suffix_and_counter_keep_the_extension() {
        let rule = RenameRule {
            prefix: "img_".to_string(),
            suffix: "_x".to_string(),
            counter: Some(Counter {
                start: 1,
                digits: 3,
            }),
            ..RenameRule::default()
        };
        let plan = plan(
            &[source("photo.png"), source("scan.png")],
            &existing(&[]),
            &rule,
        );

        assert_eq!(plan.items[0].to, "img_photo_x001.png");
        assert_eq!(plan.items[1].to, "img_scan_x002.png");
        assert_eq!(plan.changes(), 2);
        assert!(!plan.is_blocked());
    }

    #[test]
    fn find_and_replace_ignore_case_and_keep_the_rest() {
        let rule = RenameRule {
            find: "report".to_string(),
            replace: "summary".to_string(),
            ..RenameRule::default()
        };
        let plan = plan(&[source("Report_2026.txt")], &existing(&[]), &rule);

        assert_eq!(plan.items[0].to, "summary_2026.txt");
    }

    #[test]
    fn directories_have_no_extension_and_counter_is_plain() {
        let rule = RenameRule {
            prefix: "dir_".to_string(),
            counter: Some(Counter {
                start: 10,
                digits: 1,
            }),
            ..RenameRule::default()
        };
        let plan = plan(&[directory("logs")], &existing(&[]), &rule);

        assert_eq!(plan.items[0].to, "dir_logs10");
    }

    #[test]
    fn unchanged_names_are_reported_but_not_applied() {
        let plan = plan(
            &[source("report.txt")],
            &existing(&["report.txt"]),
            &RenameRule::default(),
        );

        assert_eq!(plan.items[0].status, RenameStatus::Unchanged);
        assert!(plan.pairs().is_empty());
        assert!(!plan.is_blocked());
    }

    #[test]
    fn case_only_change_is_not_a_change() {
        let rule = RenameRule {
            find: "a".to_string(),
            replace: "A".to_string(),
            ..RenameRule::default()
        };
        let plan = plan(&[source("a.txt")], &existing(&["a.txt"]), &rule);

        assert_eq!(plan.items[0].status, RenameStatus::Unchanged);
    }

    #[test]
    fn occupied_name_blocks_the_plan() {
        let rule = RenameRule {
            prefix: "new_".to_string(),
            ..RenameRule::default()
        };
        let plan = plan(&[source("a.txt")], &existing(&["new_a.txt"]), &rule);

        assert_eq!(plan.items[0].status, RenameStatus::Taken);
        assert_eq!(plan.blocked(), 1);
        assert!(plan.is_blocked());
    }

    #[test]
    fn names_occupied_by_selected_items_also_block() {
        // Обмен имён a.txt ↔ b.txt через префиксы не выполняется построчно,
        // поэтому план честно показывает занятые имена.
        let rule = RenameRule {
            find: "a".to_string(),
            replace: "b".to_string(),
            ..RenameRule::default()
        };
        let plan = plan(
            &[source("a.txt"), source("b.txt")],
            &existing(&["a.txt", "b.txt"]),
            &rule,
        );

        assert!(plan.items.iter().all(|item| !item.is_change()));
        assert_eq!(plan.blocked(), 1);
    }

    #[test]
    fn duplicate_targets_are_blocked() {
        let rule = RenameRule {
            prefix: "x_".to_string(),
            ..RenameRule::default()
        };
        let plan = plan(
            &[source("a.txt"), source("A.TXT")],
            &existing(&["a.txt", "A.TXT"]),
            &rule,
        );

        assert_eq!(plan.items[0].status, RenameStatus::Duplicate);
        assert_eq!(plan.items[1].status, RenameStatus::Duplicate);
    }

    #[test]
    fn invalid_names_are_blocked() {
        let rule = RenameRule {
            prefix: "/".to_string(),
            ..RenameRule::default()
        };
        let plan = plan(&[source("a.txt")], &existing(&["a.txt"]), &rule);

        assert_eq!(plan.items[0].status, RenameStatus::Invalid);
    }

    #[test]
    fn counter_field_is_parsed_from_leading_zeros() {
        assert_eq!(parse_counter(""), CounterParse::Off);
        assert_eq!(parse_counter("   "), CounterParse::Off);
        assert_eq!(
            parse_counter("01"),
            CounterParse::Value(Counter {
                start: 1,
                digits: 2
            })
        );
        assert_eq!(
            parse_counter("42"),
            CounterParse::Value(Counter {
                start: 42,
                digits: 2
            })
        );
        assert_eq!(parse_counter("x1"), CounterParse::Invalid);
        assert_eq!(parse_counter("1234567890"), CounterParse::Invalid);
    }

    #[test]
    fn pairs_are_built_only_for_real_changes() {
        let rule = RenameRule {
            prefix: "n_".to_string(),
            ..RenameRule::default()
        };
        let plan = plan(
            &[source("a.txt"), source("b.txt")],
            &existing(&["a.txt", "b.txt", "n_b.txt"]),
            &rule,
        );

        let pairs = plan.pairs();
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].1, PathBuf::from("C:/files/n_a.txt"));
    }
}
