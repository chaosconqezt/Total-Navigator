//! Экран настройки клавиш как данные (`KEYS.md` §8).
//!
//! Сама карта привязок живёт в `keys::KeyMap`; здесь — только то, что видит
//! человек: список команд, их основная клавиша, признак «это дефолт», строка
//! фильтра, режим «нажмите новую клавишу» и сообщение о результате. Логики
//! ввода-вывода нет: сохранять в файл будет `tn-app`, когда появится формат.

use crate::command::Command;
use crate::keys::{Chord, KeyMap};
use crate::menu;

/// Одна строка экрана: команда и её current-клавиша.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyRow {
    pub command: Command,
    pub title: &'static str,
    pub chord: Option<Chord>,
    pub is_default: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeySettings {
    pub selected: usize,
    pub query: String,
    /// «Нажмите новую клавишу»: следующее нажатие связывается с командой.
    pub capturing: bool,
    /// Что сказать человеку: переназначено, отобрано у кого-то, ошибка разбора.
    pub message: Option<String>,
}

impl KeySettings {
    pub fn rows(&self, map: &KeyMap) -> Vec<KeyRow> {
        let query = self.query.to_lowercase();
        // Совпадения сортируются по близости, а не по порядку реестра: на запрос
        // «копировать» точное название обязано стоять выше «Копировать путь в
        // командную строку», иначе `Enter` в палитре запускал соседнюю команду.
        let mut pairs: Vec<(u8, usize, KeyRow)> = Command::ALL
            .iter()
            .copied()
            .filter_map(|command| {
                let title = menu::title(command).to_lowercase();
                let id = command.id();
                let chord = map
                    .primary_label(command)
                    .map(|label| label.to_lowercase())
                    .unwrap_or_default();
                let rank = if query.is_empty() || title == query || id == query {
                    0
                } else if title.starts_with(&query) {
                    1
                } else if title.contains(&query) {
                    2
                } else if id.contains(&query) {
                    3
                } else if chord.contains(&query) {
                    4
                } else {
                    return None;
                };
                Some((
                    rank,
                    title.chars().count(),
                    KeyRow {
                        command,
                        title: menu::title(command),
                        chord: map.primary_chord(command),
                        is_default: map.is_default(command),
                    },
                ))
            })
            .collect();
        // Сортировка стабильная: равные по близости и длине остаются в порядке реестра.
        pairs.sort_by_key(|(rank, title_len, _)| (*rank, *title_len));
        pairs.into_iter().map(|(_, _, row)| row).collect()
    }

    /// Подсветка при листании: не выходит за список при любом фильтре.
    pub fn move_selection(&mut self, delta: isize, count: usize) {
        if count == 0 {
            self.selected = 0;
            return;
        }
        let count = count as isize;
        let next = (self.selected as isize + delta).rem_euclid(count);
        self.selected = next as usize;
    }

    /// Строка под подсветкой — та, на которую подействует `Enter`.
    pub fn selected_row(&self, map: &KeyMap) -> Option<KeyRow> {
        self.rows(map).get(self.selected).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_screen_lists_every_command_with_its_primary_key() {
        let map = KeyMap::default_map();
        let screen = KeySettings::default();
        let rows = screen.rows(&map);
        assert_eq!(rows.len(), Command::ALL.len(), "ни одна команда не спрятана");
        let copy = rows
            .iter()
            .find(|row| row.command == Command::Copy)
            .expect("копирование в списке");
        assert_eq!(copy.title, "Копировать");
        assert_eq!(copy.chord, Chord::parse("f5"));
        assert!(copy.is_default);
    }

    #[test]
    fn the_filter_narrows_by_title_id_and_key() {
        let map = KeyMap::default_map();
        let mut screen = KeySettings {
            query: "корзин".to_string(),
            ..KeySettings::default()
        };

        let rows = screen.rows(&map);
        assert_eq!(rows.len(), 1, "фильтр находит пункт корзины");
        assert_eq!(rows[0].command, Command::TrashList);

        // После переноса массового переименования подстроку «переимен» носят две
        // команды: обычное и массовое. Фильтр обязан найти обе, а не выбрать одну.
        screen.query = "переимен".to_string();
        let rows = screen.rows(&map);
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert_eq!(rows[0].command, Command::Rename);
        assert_eq!(rows[1].command, Command::MassRename);

        // Round 50: `F2` — основная клавиша переименования, `Shift+F6` — вторая.
        // Round 58: подстроку «f2» носит ещё и `Ctrl+F2` («Подробный»), поэтому
        // строк две — но первым стоит точное совпадение клавиши.
        screen.query = "f2".to_string();
        let rows = screen.rows(&map);
        // Round 59: «f2» носит и `Shift+F2` («Сравнить каталоги»), поэтому строк
        // три — по-прежнему первым стоит точное совпадение клавиши.
        // Round 67: «f2» носит и `Alt+F2` («Выбрать диск правой панели») — строк четыре.
        assert_eq!(rows.len(), 4, "{rows:?}");
        let rename = rows
            .iter()
            .find(|row| row.command == Command::Rename)
            .expect("переименование в списке");
        assert_eq!(rename.chord, Chord::parse("f2"), "по клавише тоже ищется");
        assert!(
            rows.iter().any(|row| row.command == Command::ViewDetailed),
            "Ctrl+F2 «Подробный» тоже носит подстроку: {rows:?}"
        );
        if !rows.iter().any(|row| row.command == Command::DrivesRight) {
            panic!("Alt+F2 «Выбрать диск правой панели» тоже носит подстроку: {rows:?}");
        }

        // Вторая клавиша (`Shift+F6`) в фильтр не входит — искать по ней нельзя,
        // и это не притворство: экран показывает основную, её же и ищет.
        screen.query = "shift+f6".to_string();
        assert!(screen.rows(&map).is_empty(), "фильтр — по основной клавише");

        screen.query = "rename".to_string();
        assert_eq!(screen.rows(&map)[0].command, Command::Rename, "по id тоже ищется");
    }

    #[test]
    fn selection_never_leaves_the_visible_list() {
        let mut screen = KeySettings {
            selected: 3,
            ..KeySettings::default()
        };
        screen.move_selection(1, 5);
        assert_eq!(screen.selected, 4);
        screen.move_selection(1, 5);
        assert_eq!(screen.selected, 0, "листается по кругу");
        screen.move_selection(-1, 5);
        assert_eq!(screen.selected, 4);
        screen.move_selection(1, 0);
        assert_eq!(screen.selected, 0, "пустой список не паникует");
    }

    #[test]
    fn a_changed_key_is_no_longer_a_default() {
        let mut map = KeyMap::default_map();
        map.rebind(Command::Copy, Chord::parse("ctrl-shift-c").unwrap());
        let rows = KeySettings::default().rows(&map);
        let copy = rows
            .iter()
            .find(|row| row.command == Command::Copy)
            .expect("копирование в списке");
        assert!(!copy.is_default);
        assert_eq!(copy.chord, Chord::parse("ctrl-shift-c"));
    }
}
