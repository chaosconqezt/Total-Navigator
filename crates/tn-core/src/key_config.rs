//! Привязки клавиш как текст: то, что лежит в файле настроек (`KEYS.md` §8).
//!
//! Хранятся **только отличия от умолчаний**. Так изменение умолчания в новой
//! версии доходит до человека, который ничего не переназначал, а переназначенное
//! остаётся как было. Это то же правило, по которому запоминается вид папки.
//!
//! Формат простой и нарочно скучный — по строке на привязку:
//!
//! ```text
//! # комментарий
//! copy = ctrl-shift-c
//! ```
//!
//! Ни `toml`, ни `json` здесь не нужны: файл пишет и читает одна и та же программа,
//! а человеку важна возможность поправить строку руками. Ошибки не глотаются:
//! вызывающий получает список строк, которые не понял.

use crate::command::Command;
use crate::keys::{Chord, KeyMap};

/// Заголовок файла: версия формата и напоминание, что тут только отличия.
const HEADER: &str = "\
# total-navigator: привязки клавиш
# формат: <id команды> = <клавиша>   (например: copy = ctrl-shift-c)
# здесь только отличия от умолчаний: удалить строку = вернуть умолчание
";

/// Что в карте отличается от умолчаний: команда и её текущая основная клавиша.
pub fn overrides(map: &KeyMap) -> Vec<(Command, Chord)> {
    let defaults = KeyMap::default_map();
    let mut changed: Vec<(Command, Chord)> = Command::ALL
        .iter()
        .copied()
        .filter(|command| !map.is_default(*command))
        .filter_map(|command| {
            let chord = map.primary_chord(command)?;
            if defaults.primary_chord(command) == Some(chord) {
                return None;
            }
            Some((command, chord))
        })
        .collect();
    changed.sort_by_key(|(command, _)| command.id());
    changed
}

/// Карта в текст файла настроек.
pub fn to_text(map: &KeyMap) -> String {
    let mut text = String::from(HEADER);
    for (command, chord) in overrides(map) {
        text.push_str(command.id());
        text.push_str(" = ");
        text.push_str(&chord.id());
        text.push('\n');
    }
    text
}

/// Разобрать файл настроек поверх умолчаний.
///
/// Возвращает карту и строки, которые не удалось понять: молча пропустить
/// испорченную строку значит оставить человека с «оно почему-то не работает».
pub fn parse(text: &str) -> (KeyMap, Vec<String>) {
    let mut map = KeyMap::default_map();
    let mut problems = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((left, right)) = line.split_once('=') else {
            problems.push(format!("строка {}: нет «=»: {line}", number + 1));
            continue;
        };
        let id = left.trim();
        let key = right.trim();
        let Some(command) = Command::from_id(id) else {
            problems.push(format!("строка {}: неизвестная команда: {id}", number + 1));
            continue;
        };
        let Some(chord) = Chord::parse(key) else {
            problems.push(format!("строка {}: неизвестная клавиша: {key}", number + 1));
            continue;
        };
        map.rebind(command, chord);
    }
    (map, problems)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_machine_form_survives_a_round_trip_for_every_kind_of_key() {
        // Подпись для человека (`Ctrl+Shift+F1`) в файл не годится: `Chord::parse`
        // её не прочитает. Поэтому у клавиши есть отдельная машинная запись, и она
        // обязана разбираться обратно — для букв, функциональных и цифрового блока.
        for text in ["ctrl-shift-f1", "f5", "num+", "alt-left", "space", "ctrl-c"] {
            let chord = Chord::parse(text).unwrap_or_else(|| panic!("не разобралось: {text}"));
            assert_eq!(chord.id(), text, "запись и разбор расходятся для {text}");
        }
    }

    #[test]
    fn an_empty_file_is_the_default_map() {
        let (map, problems) = parse("");
        assert_eq!(map.bindings(), KeyMap::default_map().bindings());
        assert!(problems.is_empty());
    }

    #[test]
    fn only_differences_are_written_and_they_come_back_the_same() {
        let mut map = KeyMap::default_map();
        let original = map.primary_chord(Command::Copy).expect("умолчание есть");
        let other = Chord::parse("ctrl-shift-c").expect("клавиша");
        map.rebind(Command::Copy, other);

        let text = to_text(&map);
        assert_eq!(text.lines().filter(|line| !line.starts_with('#')).count(), 1, "{text}");
        assert!(text.contains("copy = ctrl-shift-c"), "{text}");

        let (restored, problems) = parse(&text);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(restored.primary_chord(Command::Copy), Some(other));
        assert_eq!(
            restored.primary_chord(Command::Paste),
            KeyMap::default_map().primary_chord(Command::Paste),
            "нетронутые команды остаются на умолчаниях"
        );
        assert_ne!(original, other, "тест осмыслен только на другой клавише");
    }

    #[test]
    fn a_reset_command_disappears_from_the_file() {
        let mut map = KeyMap::default_map();
        map.rebind(Command::Copy, Chord::parse("ctrl-shift-c").expect("клавиша"));
        map.reset(Command::Copy);
        let text = to_text(&map);
        assert_eq!(
            text.lines().filter(|line| !line.starts_with('#')).count(),
            0,
            "вернули умолчание — строка не нужна: {text}"
        );
    }

    #[test]
    fn broken_lines_are_named_and_the_rest_still_applies() {
        let text = "\
copy = ctrl-shift-c
это не привязка
no_such_command = f1
paste = не-клавиша
";
        let (map, problems) = parse(text);
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert!(problems[0].contains("нет «=»"), "{problems:?}");
        assert!(problems[1].contains("неизвестная команда"), "{problems:?}");
        assert!(problems[2].contains("неизвестная клавиша"), "{problems:?}");
        // Понятая строка применена, несмотря на соседние ошибки.
        assert_eq!(
            map.primary_chord(Command::Copy),
            Chord::parse("ctrl-shift-c")
        );
    }

    #[test]
    fn comments_and_blank_lines_are_not_mistakes() {
        let (_, problems) = parse("# привет\n\n   \n# copy = f1\n");
        assert!(problems.is_empty(), "{problems:?}");
    }
}
