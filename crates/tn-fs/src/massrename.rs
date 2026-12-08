//! Массовое переименование: правило, превью и проверка коллизий.
//! Модель чистая: имена и соседи приходят снаружи, поэтому диалог пересчитывает превью на каждое
//! нажатие, не обращаясь к диску из отрисовки. Правило работает с именем в одном каталоге:
//! расширение сохраняется, поиск-замена без учёта регистра. Default preview не угадывает
//! чувствительность регистра места назначения; явные rules доступны только вызывающему коду,
//! который располагает подтверждённым знанием. Имя проверяет `crate::names::check_name` (I18).

use std::collections::{HashMap, HashSet};

use std::path::{Path, PathBuf};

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

/// Поле счётчика трактуется как число: ведущие нули задают ширину. `01` — начать с 1 и печатать два
/// знака, `1` — один знак, пустая строка — счётчик выключен. Нечисловая строка — ошибка.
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
    /// Имя для показа. Не адрес: у имени могут быть байты вне UTF-8, и здесь они уже заменены.
    pub name: String,
    /// Имя как есть. `None` — источник знает имя только строкой (тесты, синтетические планы).
    pub raw: Option<std::ffi::OsString>,
    pub directory: bool,
}

impl RenameSource {
    /// Источник из записи каталога: строка для показа и байты для правила.
    pub fn new(path: PathBuf, name: std::ffi::OsString, directory: bool) -> Self {
        RenameSource {
            name: name.to_string_lossy().into_owned(),
            raw: Some(name),
            path,
            directory,
        }
    }
}

/// Насколько надёжно известно правило сравнения имён в каталоге назначения.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaseSensitivity {
    Sensitive,
    Insensitive,
    #[default]
    Unknown,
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
    /// Новое имя для показа.
    pub to: String,
    /// Новое имя как есть — то, что попадёт на диск. `None`, когда имя источника было строкой.
    pub to_raw: Option<std::ffi::OsString>,
    pub status: RenameStatus,
}

impl RenamePlanItem {
    pub fn is_change(&self) -> bool {
        self.status == RenameStatus::Change
    }

    /// Имя, которое получит запись: байты, если правило применялось к ним, иначе строка показа.
    pub fn target_name(&self) -> std::ffi::OsString {
        match &self.to_raw {
            Some(name) => name.clone(),
            None => std::ffi::OsString::from(&self.to),
        }
    }
}

/// Готовый план: все строки превью, знание о регистре каталога и признак блокировки.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RenamePlan {
    pub items: Vec<RenamePlanItem>,
    pub case_sensitivity: CaseSensitivity,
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
                (item.source.path.clone(), parent.join(item.target_name()))
            })
            .collect()
    }
}

/// Строит план с неизвестной чувствительностью регистра: процесс не делает вывод о свойствах
/// каталога только из `cfg!(windows)`. Превью показывает точные совпадения, а пользователь получает
/// предупреждение, что возможны case-fold коллизии; применение использует no-replace.
pub fn plan(
    sources: &[RenameSource],
    existing: &HashSet<std::ffi::OsString>,
    rule: &RenameRule,
) -> RenamePlan {
    plan_for(sources, existing, CaseSensitivity::Unknown, rule)
}

/// Чувствительность регистра каталога `dir` по API места назначения:
/// Windows — `FileCaseSensitiveInfo`, Linux — флаг casefold у ext4/f2fs; где API
/// не отвечает — `Unknown`. Спрашивать при открытии формы переименования, а не на
/// каждое нажатие: ответ не меняется, пока каталог тот же.
pub fn case_sensitivity_of(dir: &Path) -> CaseSensitivity {
    crate::caseprobe::probe(dir)
}

/// Строит превью с явным знанием о чувствительности регистра каталога. Вызывающий должен передать
/// факт, а не выводить его из типа ОС; `Unknown` сравнивает только точное написание.
pub fn plan_for(
    sources: &[RenameSource],
    existing: &HashSet<std::ffi::OsString>,
    sensitivity: CaseSensitivity,
    rule: &RenameRule,
) -> RenamePlan {
    let existing: HashSet<Vec<u8>> = existing
        .iter()
        .map(|name| collision_key(name, sensitivity))
        .collect();

    let mut items: Vec<RenamePlanItem> = sources
        .iter()
        .enumerate()
        .map(|(index, source)| {
            // Имя, которое не читается как UTF-8, обрабатывается байтами: правило применяется к
            // `OsStr`, и ни один байт имени не заменяется на `U+FFFD`.
            if let Some(raw) = source.raw.as_ref().filter(|raw| raw.to_str().is_none()) {
                return byte_item(source, raw, rule, index);
            }
            let to = renamed(source, rule, index);
            let status = if is_unchanged(&source.name, &to, sensitivity) {
                RenameStatus::Unchanged
            } else if check_name(&to).is_err() {
                RenameStatus::Invalid
            } else {
                RenameStatus::Change
            };
            RenamePlanItem {
                source: source.clone(),
                to,
                to_raw: None,
                status,
            }
        })
        .collect();

    let mut counts: HashMap<Vec<u8>, usize> = HashMap::new();
    for item in items.iter().filter(|item| item.is_change()) {
        *counts.entry(target_key(item, sensitivity)).or_default() += 1;
    }

    for item in &mut items {
        if !item.is_change() {
            continue;
        }
        let key = target_key(item, sensitivity);
        item.status = if counts.get(&key).copied().unwrap_or_default() > 1 {
            RenameStatus::Duplicate
        } else if existing.contains(&key) {
            RenameStatus::Taken
        } else {
            RenameStatus::Change
        };
    }

    RenamePlan {
        items,
        case_sensitivity: sensitivity,
    }
}

/// Строка плана для имени, которое не читается как UTF-8.
///
/// Байтовое правило понимает ровно то, что не требует чтения имени как текста: префикс, суффикс,
/// счётчик и замену ASCII-подстроки без учёта регистра. Всё остальное (поиск не-ASCII подстроки в
/// нечитаемом имени) — `Invalid`: отказ лучше, чем «исправил имя по-своему».
fn byte_item(
    source: &RenameSource,
    raw: &std::ffi::OsStr,
    rule: &RenameRule,
    index: usize,
) -> RenamePlanItem {
    let bytes = crate::names::name_key(raw);
    let shown_before = raw.to_string_lossy().into_owned();
    match renamed_bytes(&bytes, source.directory, rule, index) {
        Ok(to) => {
            let shown = to.to_string_lossy().into_owned();
            let unchanged = crate::names::name_key(&to) == bytes;
            let status = if unchanged {
                RenameStatus::Unchanged
            } else if crate::names::check_name_bytes(&crate::names::name_key(&to)).is_err() {
                RenameStatus::Invalid
            } else {
                RenameStatus::Change
            };
            RenamePlanItem {
                source: source.clone(),
                to: shown,
                to_raw: Some(to),
                status,
            }
        }
        Err(()) => RenamePlanItem {
            source: source.clone(),
            to: shown_before,
            to_raw: None,
            status: RenameStatus::Invalid,
        },
    }
}

/// Правило по байтам имени. `Err(())` — правило не выразить без чтения имени как текста.
fn renamed_bytes(
    bytes: &[u8],
    directory: bool,
    rule: &RenameRule,
    index: usize,
) -> Result<std::ffi::OsString, ()> {
    if !rule.find.is_ascii() || !rule.replace.is_ascii() {
        return Err(());
    }
    let (stem, extension) = split_bytes(bytes, directory);
    let stem = if rule.find.is_empty() {
        stem.to_vec()
    } else {
        replace_ascii_ignore_case(&stem, rule.find.as_bytes(), rule.replace.as_bytes())
    };
    let mut name = Vec::with_capacity(
        rule.prefix.len() + stem.len() + rule.suffix.len() + extension.len() + 8,
    );
    name.extend_from_slice(rule.prefix.as_bytes());
    name.extend_from_slice(&stem);
    name.extend_from_slice(rule.suffix.as_bytes());
    if let Some(counter) = rule.counter {
        let value = counter.start.saturating_add(index as u64);
        name.extend_from_slice(
            format!("{:0width$}", value, width = counter.digits.max(1)).as_bytes(),
        );
    }
    name.extend_from_slice(&extension);
    Ok(crate::names::name_from_key(&name))
}

/// Граница основы и расширения по байтам: последняя точка, не первая и не последняя в имени.
fn split_bytes(bytes: &[u8], directory: bool) -> (&[u8], &[u8]) {
    if directory {
        return (bytes, b"");
    }
    match bytes.iter().rposition(|byte| *byte == b'.') {
        Some(dot) if dot > 0 && dot + 1 < bytes.len() => (&bytes[..dot], &bytes[dot..]),
        _ => (bytes, b""),
    }
}

/// Замена ASCII-подстроки без учёта регистра по байтам. У имени вне UTF-8 регистр знаков вне
/// ASCII не определён, а ASCII-часть — определён; поэтому правило и ограничено ASCII.
fn replace_ascii_ignore_case(haystack: &[u8], needle: &[u8], replacement: &[u8]) -> Vec<u8> {
    if needle.is_empty() {
        return haystack.to_vec();
    }
    let mut result = Vec::with_capacity(haystack.len());
    let mut index = 0;
    while index < haystack.len() {
        let fits = index + needle.len() <= haystack.len()
            && haystack[index..index + needle.len()]
                .iter()
                .zip(needle)
                .all(|(a, b)| a.eq_ignore_ascii_case(b));
        if fits {
            result.extend_from_slice(replacement);
            index += needle.len();
        } else {
            result.push(haystack[index]);
            index += 1;
        }
    }
    result
}

/// Имя не меняется, если оно точно совпадает — или правило каталога известно как нечувствительное.
fn is_unchanged(from: &str, to: &str, sensitivity: CaseSensitivity) -> bool {
    from == to
        || (sensitivity == CaseSensitivity::Insensitive
            && fold(from, sensitivity) == fold(to, sensitivity))
}

/// Неизвестное правило оставляет имена как есть. Для нечувствительного каталога Unicode-имена
/// сворачиваются по тексту, нечитаемые — только по ASCII; no-replace остаётся защитой от гонки.
fn collision_key(name: &std::ffi::OsStr, sensitivity: CaseSensitivity) -> Vec<u8> {
    if sensitivity == CaseSensitivity::Insensitive {
        return match name.to_str() {
            Some(text) => text.to_lowercase().into_bytes(),
            None => name
                .as_encoded_bytes()
                .iter()
                .map(u8::to_ascii_lowercase)
                .collect(),
        };
    }
    name.as_encoded_bytes().to_vec()
}

fn target_key(item: &RenamePlanItem, sensitivity: CaseSensitivity) -> Vec<u8> {
    collision_key(&item.target_name(), sensitivity)
}

fn fold(name: &str, sensitivity: CaseSensitivity) -> String {
    if sensitivity == CaseSensitivity::Insensitive {
        name.to_lowercase()
    } else {
        name.to_string()
    }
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
        // Символы нижнего регистра считаем по мере сборки: пересчёт
        // `folded.chars().count()` на каждую итерацию сканировал накопленный
        // префикс заново (квадрат на длинных именах в превью).
        let mut folded_chars = 0usize;
        let mut end = index;
        while end < characters.len() && folded_chars < needle_len {
            let lower: String = characters[end].to_lowercase().collect();
            folded_chars += lower.chars().count();
            folded.push_str(&lower);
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
            raw: None,
            directory: false,
        }
    }

    fn directory(name: &str) -> RenameSource {
        RenameSource {
            directory: true,
            ..source(name)
        }
    }

    fn existing(names: &[&str]) -> HashSet<std::ffi::OsString> {
        names.iter().map(std::ffi::OsString::from).collect()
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
    fn replace_ignore_case_counts_expanding_lowercase_once() {
        // `İ` в нижнем регистре — два символа (`i` + combining dot): счётчик
        // окна обязан сойтись с длиной иглы после одного исходного символа,
        // а перелёт окна через границу совпадения — прежний, как до счётчика.
        assert_eq!(
            replace_ignore_case("İstanbul.txt", "i̇stanbul", "CONST"),
            "CONST.txt"
        );
        assert_eq!(replace_ignore_case("aİb", "i̇", "X"), "aXb");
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

    /// Контракт **Windows**: регистр не считается изменением имени. На Linux то же
    /// правило даёт `Change` — это проверяет `a_case_change_is_a_rename_on_unix_and_a_no_op_on_windows`.
    #[test]
    fn case_only_change_is_not_a_change_where_case_is_ignored() {
        let rule = RenameRule {
            find: "a".to_string(),
            replace: "A".to_string(),
            ..RenameRule::default()
        };
        let plan = plan_for(
            &[source("a.txt")],
            &existing(&["a.txt"]),
            CaseSensitivity::Insensitive,
            &rule,
        );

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

    /// Контракт **Windows**: два будущих имени, различающихся регистром, — один и тот же файл.
    #[test]
    fn duplicate_targets_are_blocked_where_case_is_ignored() {
        let rule = RenameRule {
            prefix: "x_".to_string(),
            ..RenameRule::default()
        };
        let plan = plan_for(
            &[source("a.txt"), source("A.TXT")],
            &existing(&["a.txt", "A.TXT"]),
            CaseSensitivity::Insensitive,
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

    /// правило применяется к байтам, а не к строке с заменителем.
    #[cfg(unix)]
    #[test]
    fn a_rule_on_bytes_keeps_the_byte_of_the_name() {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let raw = std::ffi::OsString::from_vec(b"caf\xE9.txt".to_vec());
        let source = RenameSource::new(PathBuf::from("C:/files").join(&raw), raw.clone(), false);
        let rule = RenameRule {
            prefix: "new-".to_string(),
            ..RenameRule::default()
        };
        let built = plan(&[source], &HashSet::new(), &rule);
        let item = &built.items[0];
        assert_eq!(item.status, RenameStatus::Change);
        assert_eq!(
            item.target_name().as_bytes(),
            b"new-caf\xE9.txt",
            "исходный байт имени остаётся на месте"
        );
        let (_, to) = built.pairs().remove(0);
        assert_eq!(
            to.file_name().expect("имя").as_bytes(),
            b"new-caf\xE9.txt",
            "на диск идёт байтовое имя"
        );
    }

    /// Цель из не-UTF8 байтов не занята именем, чья lossy-строка совпала: `p\xFF`
    /// и буквальное `p�` — разные имена, ложного Taken быть не должно.
    #[cfg(unix)]
    #[test]
    fn a_byte_target_is_not_taken_by_a_lossy_equal_name() {
        use std::os::unix::ffi::OsStringExt;
        let raw = std::ffi::OsString::from_vec(b"p\xFF.txt".to_vec());
        let source = RenameSource::new(PathBuf::from("C:/files").join(&raw), raw, false);
        let rule = RenameRule {
            prefix: "new-".to_string(),
            ..RenameRule::default()
        };
        let built = plan(
            std::slice::from_ref(&source),
            &existing(&["new-p\u{fffd}.txt"]),
            &rule,
        );
        assert_eq!(
            built.items[0].status,
            RenameStatus::Change,
            "байты new-p\\xFF.txt не равны буквальным new-p\u{fffd}.txt"
        );
        let different = HashSet::from([std::ffi::OsString::from_vec(b"new-p\xFE.txt".to_vec())]);
        assert_eq!(
            plan(std::slice::from_ref(&source), &different, &rule).items[0].status,
            RenameStatus::Change
        );
        let same_ignoring_ascii_case =
            HashSet::from([std::ffi::OsString::from_vec(b"NEW-P\xFF.txt".to_vec())]);
        assert_eq!(
            plan_for(
                &[source],
                &same_ignoring_ascii_case,
                CaseSensitivity::Insensitive,
                &rule
            )
            .items[0]
                .status,
            RenameStatus::Taken
        );
    }

    /// Байтовое правило понимает замену ASCII без учёта регистра — и отказывает там, где нужен
    /// текст: поиск не-ASCII подстроки в нечитаемом имени не выразить, и лучше `Invalid`, чем догадка.
    #[cfg(unix)]
    #[test]
    fn a_text_only_rule_on_a_byte_name_is_blocked_instead_of_guessed() {
        use std::os::unix::ffi::OsStringExt;
        let raw = std::ffi::OsString::from_vec(b"CAF\xE9.txt".to_vec());
        let source = RenameSource::new(PathBuf::from("C:/files").join(&raw), raw, false);

        let ascii = RenameRule {
            find: "caf".to_string(),
            replace: "tea".to_string(),
            ..RenameRule::default()
        };
        let by_bytes = plan(&[source.clone()], &HashSet::new(), &ascii);
        assert_eq!(by_bytes.items[0].status, RenameStatus::Change);
        assert_eq!(
            by_bytes.items[0].target_name().to_str(),
            None,
            "цель по-прежнему не текст"
        );
        assert!(
            by_bytes.items[0]
                .target_name()
                .to_string_lossy()
                .starts_with("tea")
        );

        let text_only = RenameRule {
            find: "кафе".to_string(),
            replace: "чай".to_string(),
            ..RenameRule::default()
        };
        let by_text = plan(&[source], &HashSet::new(), &text_only);
        assert_eq!(
            by_text.items[0].status,
            RenameStatus::Invalid,
            "правило, которому нужен текст, не применяется к байтам"
        );
        assert!(by_text.is_blocked(), "план не выполняется");
        assert!(by_text.pairs().is_empty());
    }

    /// регистр — правило места назначения. На Linux `a.txt → A.txt` — законное
    /// переименование; на Windows это то же имя, и строка «не меняется».
    #[test]
    fn a_case_change_is_a_rename_on_unix_and_a_no_op_on_windows() {
        let source = source("a.txt");
        let rule = RenameRule {
            find: "a".to_string(),
            replace: "A".to_string(),
            ..RenameRule::default()
        };
        let unix = plan_for(
            &[source.clone()],
            &HashSet::new(),
            CaseSensitivity::Sensitive,
            &rule,
        );
        assert_eq!(unix.items[0].status, RenameStatus::Change);
        assert_eq!(unix.items[0].to, "A.txt");

        let windows = plan_for(
            &[source],
            &HashSet::new(),
            CaseSensitivity::Insensitive,
            &rule,
        );
        assert_eq!(
            windows.items[0].status,
            RenameStatus::Unchanged,
            "на Windows регистр — не изменение имени"
        );
    }

    #[test]
    fn unknown_case_sensitivity_warns_without_claiming_a_case_only_name_is_taken() {
        let source = source("notes.txt");
        let existing = existing(&["Readme.txt"]);
        let rule = RenameRule {
            find: "notes".to_string(),
            replace: "README".to_string(),
            ..RenameRule::default()
        };

        let unknown = plan_for(
            &[source.clone()],
            &existing,
            CaseSensitivity::Unknown,
            &rule,
        );
        assert_eq!(unknown.case_sensitivity, CaseSensitivity::Unknown);
        assert_eq!(unknown.items[0].status, RenameStatus::Change);
        assert!(!unknown.is_blocked(), "Unknown не превращается в запрет");

        let known_insensitive = plan_for(&[source], &existing, CaseSensitivity::Insensitive, &rule);
        assert_eq!(known_insensitive.items[0].status, RenameStatus::Taken);
    }

    /// занятость имени тоже решается правилами тома.
    #[test]
    fn a_taken_name_is_judged_by_the_case_rules_of_the_volume() {
        let source = source("notes.txt");
        let mut existing = HashSet::new();
        existing.insert(std::ffi::OsString::from("Readme.txt"));
        let rule = RenameRule {
            find: "notes".to_string(),
            replace: "README".to_string(),
            ..RenameRule::default()
        };

        let unix = plan_for(
            &[source.clone()],
            &existing,
            CaseSensitivity::Sensitive,
            &rule,
        );
        assert_eq!(
            unix.items[0].status,
            RenameStatus::Change,
            "на Linux README.txt и Readme.txt — разные имена: {:?}",
            unix.items[0]
        );

        let windows = plan_for(&[source], &existing, CaseSensitivity::Insensitive, &rule);
        assert_eq!(
            windows.items[0].status,
            RenameStatus::Taken,
            "на Windows это одно имя"
        );
    }

    /// «дубликаты» — тоже по правилам тома. Два имени, различающиеся регистром, на
    /// Linux живут рядом и не мешают друг другу.
    #[test]
    fn case_only_twins_are_duplicates_only_where_case_is_ignored() {
        let sources = vec![source("XA.txt"), source("Xa.txt")];
        let rule = RenameRule {
            prefix: "keep-".to_string(),
            ..RenameRule::default()
        };
        let unix = plan_for(&sources, &HashSet::new(), CaseSensitivity::Sensitive, &rule);
        assert!(
            unix.items
                .iter()
                .all(|item| item.status == RenameStatus::Change),
            "на Linux оба имени законны: {:?}",
            unix.items
        );

        let windows = plan_for(
            &sources,
            &HashSet::new(),
            CaseSensitivity::Insensitive,
            &rule,
        );
        assert!(
            windows
                .items
                .iter()
                .all(|item| item.status == RenameStatus::Duplicate),
            "на Windows это один и тот же будущий файл: {:?}",
            windows.items
        );
    }
}
