//! Снимок `tn-shell` → то, что рисует вьюха.
//! Ни GPUI, ни файловых вызовов: только превращение готовых строк в роли. Поэтому конверсия
//! проверяется тестами на настоящих `RowSnapshot`, собранных вручную, — без дисплея и без GPU.

use tn_core::entry::EntryKind;
use tn_shell::{PaneSnapshot, RowSnapshot, Side};

use crate::roles::{RowFlags, RowStyle, row_style};

/// Одна строка, решённая моделью: вид + уже отформатированные поля.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    /// Полный путь: по нему окно рисует миниатюру в режиме эскизов.
    pub path: String,
    /// Подпись готового эскиза — показывается вместо размера, если он есть.
    pub thumb: Option<String>,
    pub size: String,
    pub date: String,
    pub style: RowStyle,
    /// Вид элемента из модели. Не выводится из `style` или подписи размера:
    /// отмеченный каталог с измеренным размером — всё ещё каталог.
    pub kind: EntryKind,
}

/// Панель, решённая моделью.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pane {
    pub path: String,
    pub filter: String,
    pub active: bool,
    /// Краткий вид: только имена, без колонок размера и даты.
    pub brief: bool,
    /// Эскизы (`Ctrl+Shift+F1`): строки рисуются с миниатюрой.
    pub thumbnails: bool,
    /// «Только выделенные» — подпись в шапке панели.
    pub marked_only: bool,
    /// Верхняя видимая строка: её ведёт колесо (`tn-shell::scroll`), не вьюха.
    pub scroll: usize,
    pub rows: Vec<Row>,
}

impl Row {
    /// Знак отметки для **текстового** экрана: `*` в отдельной колонке.
    /// В окне значка нет, как нет и полоски: отметка там — только цвет имени. Текстовый экран цвета не
    /// показывает, поэтому у него остаётся знак — иначе отметку в протоколе не увидеть.
    pub fn marker(&self) -> &'static str {
        if self.style.name == crate::roles::NameColor::Marked {
            "*"
        } else {
            ""
        }
    }
}

impl Pane {
    /// Строка под курсором: её знает роль (`Background::Cursor`), а не порядок
    /// в списке — так прокрутка не разойдётся с заливкой.
    pub fn cursor_row(&self) -> usize {
        self.rows
            .iter()
            .position(|row| row.style.background == crate::roles::Background::Cursor)
            .unwrap_or(0)
    }

    /// Окно отрисовки: `visible` строк от позиции прокрутки. Курсор может быть
    /// выше или ниже только до тех пор, пока панель не привела окно в порядок
    /// (`Pane::ensure_visible`), поэтому окно не ищет курсор само.
    pub fn window(&self, visible: usize) -> std::ops::Range<usize> {
        if visible == 0 || self.rows.len() <= visible {
            return 0..self.rows.len();
        }
        let top = self.scroll.min(self.rows.len() - visible);
        top..top + visible
    }
}

/// Роль строки из снимка. Отметка и курсор приходят флагами, а не угадываются
/// по имени: у `..` и у скрытого файла имени достаточно, но у отметки — нет.
pub fn row_of(snapshot: &RowSnapshot) -> Row {
    let style = row_style(RowFlags::of(
        snapshot.kind,
        snapshot.cursor,
        snapshot.marked,
        snapshot.hidden,
    ));
    Row {
        name: snapshot.name.clone(),
        path: snapshot.path.clone(),
        thumb: snapshot.thumb.clone(),
        size: snapshot.size.clone(),
        date: snapshot.date.clone(),
        style,
        kind: snapshot.kind,
    }
}

/// Панель, в которой живёт быстрый просмотр: всегда неактивная, а не третья колонка.
/// Активная панель остаётся списком под курсором, содержимое показывается рядом.
pub fn quick_pane(active: Side) -> Side {
    active.other()
}

pub fn pane_of(snapshot: &PaneSnapshot) -> Pane {
    Pane {
        path: snapshot.path.clone(),
        filter: snapshot.filter.clone(),
        active: snapshot.active,
        brief: snapshot.view == tn_core::pane::ViewMode::Brief,
        thumbnails: snapshot.view == tn_core::pane::ViewMode::Thumbnails,
        marked_only: snapshot.marked_only,
        scroll: snapshot.scroll,
        rows: snapshot.rows.iter().map(row_of).collect(),
    }
}

/// Строка `..` не считается ни файлом, ни каталогом в статистике вида.
/// Вид берётся из `Row::kind`: раньше он угадывался по подписи размера (`"<dir>"`), и отмеченный
/// каталог с измеренным размером посчитался бы файлом — сводка в шапке врала бы.
pub fn counts(rows: &[Row]) -> (usize, usize) {
    let mut files = 0;
    let mut dirs = 0;
    for row in rows {
        match row.kind {
            EntryKind::Parent => {}
            EntryKind::Dir => dirs += 1,
            EntryKind::File => files += 1,
        }
    }
    (files, dirs)
}

/// Строка-подсказка «каталогов ... файлов ...» для нижней строки вьюхи.
pub fn summary(pane: &Pane) -> String {
    let (files, dirs) = counts(&pane.rows);
    let mut text = format!("{dirs} кат., {files} файл.");
    if pane.marked_only {
        text.push_str(" только отмеченные");
    }
    if !pane.filter.is_empty() {
        text.push_str(&format!(" фильтр: {}", pane.filter));
    }
    text
}

/// Прямоугольник окна в экранных координатах (без привязки к типам GPUI).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Позиция дочернего окна (`F3`/`F4`) строго по центру родителя с прижатием к его рамке,
/// если родитель меньше запрошенного размера (`.agents/skills/ui/SKILL.md` §5).
pub fn centered_in_parent(
    parent: WindowRect,
    desired_width: f32,
    desired_height: f32,
) -> WindowRect {
    let width = desired_width.min(parent.width);
    let height = desired_height.min(parent.height);
    WindowRect {
        x: parent.x + (parent.width - width) * 0.5,
        y: parent.y + (parent.height - height) * 0.5,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::roles::{Background, NameColor};
    use tn_core::entry::EntryKind;

    fn row(name: &str, kind: EntryKind, cursor: bool, marked: bool, hidden: bool) -> RowSnapshot {
        RowSnapshot {
            name: name.to_string(),
            path: format!("/tmp/demo/{name}"),
            thumb: None,
            size: if kind == EntryKind::Dir || kind == EntryKind::Parent {
                "<dir>".to_string()
            } else {
                "12 B".to_string()
            },
            date: "01.02.2026 03:04".to_string(),
            kind,
            cursor,
            marked,
            hidden,
        }
    }

    fn pane(rows: Vec<RowSnapshot>) -> PaneSnapshot {
        PaneSnapshot {
            path: "/tmp/demo".to_string(),
            active: true,
            filter: String::new(),
            scroll: 0,
            rows,
            view: tn_core::pane::ViewMode::Detailed,
            marked_only: false,
        }
    }

    #[test]
    fn the_brief_view_is_a_flag_and_the_summary_names_the_marked_filter() {
        // `Ctrl+F1` в окне: режим приходит снимком, а не догадкой вьюхи, и
        // «только отмеченные» подписано в шапке панели.
        let mut source = pane(vec![
            row("..", EntryKind::Parent, true, false, false),
            row("a.txt", EntryKind::File, false, false, false),
        ]);
        source.view = tn_core::pane::ViewMode::Brief;
        source.marked_only = true;
        let view = pane_of(&source);
        assert!(view.brief, "режим дошёл до вида");
        assert!(view.marked_only);
        let text = summary(&view);
        assert!(text.contains("только отмеченные"), "{text}");
    }

    #[test]
    fn snapshot_becomes_roles_and_keeps_the_order() {
        let source = pane(vec![
            row("..", EntryKind::Parent, true, false, false),
            row("alpha", EntryKind::Dir, false, false, false),
            row(".hidden", EntryKind::File, false, true, true),
            row("a.txt", EntryKind::File, false, false, false),
        ]);
        let view = pane_of(&source);

        let names: Vec<&str> = view.rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, vec!["..", "alpha", ".hidden", "a.txt"]);
        assert_eq!(view.rows[0].style.background, Background::Cursor);
        assert_eq!(view.rows[1].style.name, NameColor::Directory);
        assert_eq!(view.rows[2].style.name, NameColor::Marked);
        assert!(view.rows[2].style.dim, "скрытый и отмеченный — бледный, но отмечен");
        assert_eq!(
            view.rows[2].style.name,
            crate::roles::NameColor::Marked,
            "отметка видна только цветом имени"
        );
        assert_eq!(view.rows[3].style.name, NameColor::Normal);
    }

    #[test]
    fn the_summary_counts_files_and_directories_but_not_the_parent_row() {
        let view = pane_of(&pane(vec![
            row("..", EntryKind::Parent, true, false, false),
            row("alpha", EntryKind::Dir, false, false, false),
            row("beta", EntryKind::Dir, false, true, false),
            row("a.txt", EntryKind::File, false, false, false),
        ]));
        assert_eq!((1, 2), counts(&view.rows));
        assert_eq!(summary(&view), "2 кат., 1 файл.");
    }

    #[test]
    fn a_marked_row_has_a_sign_and_an_unmarked_one_does_not() {
        // Отметку видно не только цветом: у отмеченной строки есть знак `*`,
        // у отмеченного скрытого файла он тоже остаётся (он лишь бледнее).
        let view = pane_of(&pane(vec![
            row("..", EntryKind::Parent, true, false, false),
            row("alpha", EntryKind::Dir, false, false, false),
            row("beta", EntryKind::Dir, false, true, false),
            row(".hidden", EntryKind::File, false, true, true),
            row("a.txt", EntryKind::File, false, false, false),
        ]));
        let markers: Vec<&str> = view.rows.iter().map(Row::marker).collect();
        assert_eq!(markers, vec!["", "", "*", "*", ""]);
        assert!(!view.rows[2].name.contains('*'), "знак — отдельная колонка");
    }

    #[test]
    fn a_marked_directory_with_a_measured_size_is_still_a_directory() {
        // На скриншоте в шапке «4 кат., 5 файл.» при четырёх отмеченных строках.
        // Вид нельзя брать из подписи размера: как только каталог измерен
        // («1.2 MiB»), подпись перестаёт быть `<dir>`, а каталог им быть не перестаёт.
        let mut measured = row("beta", EntryKind::Dir, false, true, false);
        measured.size = "1.2 MiB".to_string();
        let mut plain = row("gamma", EntryKind::Dir, false, false, false);
        plain.size = "800.0 KiB".to_string();
        let view = pane_of(&pane(vec![
            row("..", EntryKind::Parent, true, false, false),
            measured,
            plain,
            row("a.txt", EntryKind::File, false, true, false),
        ]));
        assert_eq!((1, 2), counts(&view.rows));
        assert_eq!(summary(&view), "2 кат., 1 файл.");
        assert_eq!(
            view.rows[1].style.name,
            NameColor::Marked,
            "отметка всё равно видна"
        );
    }

    #[test]
    fn the_draw_window_starts_at_the_scroll_and_never_runs_past_the_list() {
        let rows: Vec<RowSnapshot> = (0..100)
            .map(|index| row(&format!("f{index}"), EntryKind::File, index == 60, false, false))
            .collect();
        let mut snapshot = pane(rows);
        snapshot.scroll = 58;
        let view = pane_of(&snapshot);
        assert_eq!(view.cursor_row(), 60);
        assert_eq!(view.scroll, 58, "прокрутку задаёт панель, не вьюха");
        assert_eq!(view.window(6), 58..64);

        // Прокрутка за конец списка подрезается окном, а не паникой.
        snapshot.scroll = 99;
        assert_eq!(pane_of(&snapshot).window(6), 94..100);

        let small = pane_of(&pane(vec![row("a", EntryKind::File, false, false, false)]));
        assert_eq!(small.window(6), 0..1, "короткий список рисуется целиком");
    }

    #[test]
    fn the_filter_is_visible_in_the_summary() {
        let mut source = pane(vec![row("a.txt", EntryKind::File, true, false, false)]);
        source.filter = "txt".to_string();
        let view = pane_of(&source);
        assert_eq!(summary(&view), "0 кат., 1 файл. фильтр: txt");
    }

    #[test]
    fn child_window_rect_centers_on_parent_and_clamps_inside_smaller_parent() {
        // Родительское окно на втором мониторе (x = 2100): дочернее встаёт ровно по его центру,
        // а не улетает в (0, 0) основного дисплея.
        let second_monitor_parent = WindowRect {
            x: 2100.0,
            y: 140.0,
            width: 1180.0,
            height: 760.0,
        };
        let child = centered_in_parent(second_monitor_parent, 900.0, 620.0);
        assert_eq!(
            child,
            WindowRect {
                x: 2240.0,
                y: 210.0,
                width: 900.0,
                height: 620.0,
            }
        );

        // Компактный родитель меньше 900×620: дочернее окно поджимается к рамке родителя
        // и не вывешивается ни за один край.
        let compact_parent = WindowRect {
            x: 320.0,
            y: 180.0,
            width: 720.0,
            height: 500.0,
        };
        let clamped = centered_in_parent(compact_parent, 900.0, 620.0);
        assert_eq!(clamped, compact_parent);
    }
}
