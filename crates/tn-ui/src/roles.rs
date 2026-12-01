//! Роли строк панели — данные, которые вьюха только рисует (`INVARIANTS.md` I15).
//!
//! Здесь нет ни цвета, ни размера: только решение «эта строка — курсор / отмечена /
//! скрыта / каталог». Цвета и плотность даёт семейная тема `gpui-kit-theme`, поэтому
//! вьюха не выбирает цвет сама.

use tn_core::entry::EntryKind;

/// Прозрачность для скрытых файлов и неактивного курсора. Одна константа на всё
/// приложение: бледность — не отдельный токен темы, а множитель.
pub const DIM_OPACITY: f32 = 0.55;

/// Что с этой строкой случилось в модели.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RowFlags {
    pub cursor: bool,
    pub marked: bool,
    pub hidden: bool,
    pub dir: bool,
    pub parent: bool,
}

impl RowFlags {
    pub fn of(kind: EntryKind, cursor: bool, marked: bool, hidden: bool) -> Self {
        Self {
            cursor,
            marked,
            hidden,
            dir: kind == EntryKind::Dir,
            parent: kind == EntryKind::Parent,
        }
    }
}

/// Заливка строки. В списке она ровно одна — под курсором (правило TC).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Background {
    None,
    Cursor,
}

/// Цвет имени.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameColor {
    Normal,
    Directory,
    Marked,
    Parent,
}

/// Полный вид строки.
///
/// Полоски у отметки нет (round 68): отметка — **только цвет имени**. Два
/// признака на одну вещь (цвет и полоса слева) читались как две разные отметки.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowStyle {
    pub background: Background,
    pub name: NameColor,
    /// Скрытые файлы бледнее, но не теряют отметку.
    pub dim: bool,
}

/// Правило приоритета: курсор решает заливку, отметка — цвет имени,
/// остальное — каталог/родитель, а бледность добавляется последней и ничего не отменяет.
pub fn row_style(flags: RowFlags) -> RowStyle {
    let background = if flags.cursor {
        Background::Cursor
    } else {
        Background::None
    };
    let name = if flags.marked {
        NameColor::Marked
    } else if flags.parent {
        NameColor::Parent
    } else if flags.dir {
        NameColor::Directory
    } else {
        NameColor::Normal
    };
    RowStyle {
        background,
        name,
        dim: flags.hidden,
    }
}

/// Виды всех строк панели. Отдельная функция, потому что «ровно одна заливка» —
/// свойство списка, а не строки, и проверяется тестом.
pub fn rows_style(entries: &[(EntryKind, bool, bool, bool)]) -> Vec<RowStyle> {
    entries
        .iter()
        .map(|(kind, cursor, marked, hidden)| {
            row_style(RowFlags::of(*kind, *cursor, *marked, *hidden))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exactly_one_row_is_filled_and_it_is_the_cursor() {
        let entries = vec![
            (EntryKind::Parent, false, false, false),
            (EntryKind::Dir, false, false, false),
            (EntryKind::File, true, true, false),
            (EntryKind::File, false, true, false),
        ];
        let styles = rows_style(&entries);
        let filled: Vec<usize> = styles
            .iter()
            .enumerate()
            .filter(|(_, style)| style.background == Background::Cursor)
            .map(|(index, _)| index)
            .collect();
        assert_eq!(filled, vec![2], "заливка только под курсором");
    }

    #[test]
    fn mark_paints_only_the_name_even_for_directories() {
        // Отметка — цвет имени и ничего больше: ни заливки, ни полоски.
        let dir_marked = row_style(RowFlags::of(EntryKind::Dir, false, true, false));
        assert_eq!(dir_marked.name, NameColor::Marked);
        assert_eq!(dir_marked.background, Background::None);
        let plain_dir = row_style(RowFlags::of(EntryKind::Dir, false, false, false));
        assert_eq!(plain_dir.name, NameColor::Directory);
        assert_eq!(plain_dir.background, Background::None);
    }

    #[test]
    fn hidden_dims_without_erasing_the_mark() {
        let hidden_marked = row_style(RowFlags::of(EntryKind::File, false, true, true));
        assert!(hidden_marked.dim);
        assert_eq!(hidden_marked.name, NameColor::Marked);
        let hidden_plain = row_style(RowFlags::of(EntryKind::File, false, false, true));
        assert_eq!(hidden_plain.name, NameColor::Normal);
        assert!(hidden_plain.dim);
    }

    #[test]
    fn parent_row_is_never_a_directory_colour() {
        let parent = row_style(RowFlags::of(EntryKind::Parent, false, false, false));
        assert_eq!(parent.name, NameColor::Parent);
        let cursor_parent = row_style(RowFlags::of(EntryKind::Parent, true, false, false));
        assert_eq!(cursor_parent.background, Background::Cursor);
        assert_eq!(cursor_parent.name, NameColor::Parent);
    }
}
