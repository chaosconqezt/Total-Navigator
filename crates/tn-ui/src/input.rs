//! Клавиатура окна → строка привязки протокола.
//! Здесь нет GPUI: приходит уже разобранное нажатие («F5», `Ctrl`, `Shift`), а выходит та же строка,
//! что принимает `tn-tui` и `tn-shell::press` — `f5`, `ctrl-shift-k`, `shift-delete`. Поэтому
//! «нажатие в окне → команда» проверяется тестами без дисплея: одна карта привязок на GUI и TUI (I9).

/// Что нажали: имя клавиши так, как его даёт платформа, и три модификатора.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Press<'a> {
    pub key: &'a str,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl<'a> Press<'a> {
    pub fn new(key: &'a str, ctrl: bool, alt: bool, shift: bool) -> Self {
        Self {
            key,
            ctrl,
            alt,
            shift,
        }
    }
}

/// Имя клавиши платформы → имя, которое понимает `tn_core::keys::Chord::parse`. Совпадающие имена
/// (`escape`, `up`, `f5`) проходят как есть, одиночный символ приводится к нижнему регистру. Всё
/// остальное (`media-play-pause`, мёртвые клавиши) не привязывается: съесть нажатие молча хуже, чем не услышать.
fn key_name(key: &str) -> Option<String> {
    // Пробел — это клавиша, а не пустая строка: `trim` съел бы его целиком, и
    // `space` в окне не работал бы, хотя в протоколе работает.
    if key == " " {
        return Some("space".to_string());
    }
    let lowered = key.trim().to_lowercase();
    if lowered.is_empty() {
        return None;
    }
    let name = match lowered.as_str() {
        " " | "space" => "space",
        "escape" | "esc" => "escape",
        "return" | "enter" => "enter",
        "tab" => "tab",
        "backspace" => "backspace",
        "delete" | "del" => "delete",
        "insert" | "ins" => "insert",
        "home" => "home",
        "end" => "end",
        "pageup" | "page_up" => "pageup",
        "pagedown" | "page_down" => "pagedown",
        "arrowup" | "up" => "up",
        "arrowdown" | "down" => "down",
        "arrowleft" | "left" => "left",
        "arrowright" | "right" => "right",
        other => {
            let mut chars = other.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) if c.is_alphanumeric() => return Some(c.to_string()),
                (Some('+'), None) => "num+",
                (Some('-'), None) => "num-",
                (Some('*'), None) => "num*",
                (Some('/'), None) => "num/",
                _ => {
                    let stripped = other.strip_prefix('f')?;
                    let number: u8 = stripped.parse().ok()?;
                    if (1..=24).contains(&number) {
                        return Some(other.to_string());
                    }
                    return None;
                }
            }
        }
    };
    Some(name.to_string())
}

/// Строка привязки для `tn-shell`: `ctrl-alt-shift-f5`, `shift-delete`, `num+`. Порядок модификаторов
/// фиксирован (`KEYS.md` §1.3): иначе `ctrl-shift-k` и `shift-ctrl-k` были бы разными строками.
pub fn chord_text(press: Press<'_>) -> Option<String> {
    let key = key_name(press.key)?;
    let mut text = String::new();
    if press.ctrl {
        text.push_str("ctrl-");
    }
    if press.alt {
        text.push_str("alt-");
    }
    if press.shift {
        text.push_str("shift-");
    }
    text.push_str(&key);
    Some(text)
}

/// Что человек набрал в поле: символ с учётом `Shift`, а не строка привязки.
/// Полю поиска нужен символ: `shift-a` для карты клавиш — привязка, а для поля — буква `A`; пробел
/// приходит отдельным именем. Клавиши без символа (стрелки, `F5`, модификаторы) возвращают `None`:
/// поле их не печатает, они остаются окну.
pub fn typed_char(key: &str, shift: bool) -> Option<char> {
    if key == " " || key == "space" {
        return Some(' ');
    }
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        // Имена клавиш длиннее одного знака (`left`, `f5`, `escape`), поэтому
        // одиночный знак — это набранный символ. Знаки препинания тоже: запрос
        // `error-500` или `a/b` иначе было бы не набрать.
        (Some(ch), None) if !ch.is_control() && !ch.is_whitespace() => {
            if shift {
                Some(ch.to_uppercase().next().unwrap_or(ch))
            } else {
                Some(ch)
            }
        }
        _ => None,
    }
}

/// Имя клавиши платформы — именованная (непечатная) клавиша управления или навигации.
pub fn is_named_key(key: &str) -> bool {
    if key == " " {
        return true;
    }
    let lowered = key.trim().to_lowercase();
    match lowered.as_str() {
        "" | " " | "space" | "escape" | "esc" | "return" | "enter" | "tab" | "backspace"
        | "delete" | "del" | "insert" | "ins" | "home" | "end" | "pageup" | "page_up"
        | "pagedown" | "page_down" | "arrowup" | "up" | "arrowdown" | "down" | "arrowleft"
        | "left" | "arrowright" | "right" => true,
        other => other
            .strip_prefix('f')
            .and_then(|rest| rest.parse::<u8>().ok())
            .is_some_and(|n| (1..=24).contains(&n)),
    }
}

/// Символ по раскладке ОС (`key_char`), если он есть и клавиша не управляющая;
/// иначе запасной разбор по имени клавиши и `Shift`.
pub fn layout_char(key: &str, key_char: Option<&str>, shift: bool) -> Option<char> {
    if is_named_key(key) {
        return None;
    }
    if let Some(ch_str) = key_char {
        let mut chars = ch_str.chars();
        if let (Some(ch), None) = (chars.next(), chars.next())
            && !ch.is_control()
        {
            return Some(ch);
        }
    }
    typed_char(key, shift)
}

/// Клавиша для слоя поверх текстового окна. Текстовые модалки получают символ раскладки,
/// даже если клавиша не имеет имени для карты привязок (`:` на Shift+3); меню и захват
/// привязки получают обычную chord-строку. Платформенный модификатор не печатает символ.
pub fn layered_key_text(
    press: Press<'_>,
    platform: bool,
    key_char: Option<&str>,
    text_entry: bool,
) -> Option<String> {
    if platform {
        return None;
    }
    let typed = if text_entry && !press.ctrl && !press.alt {
        layout_char(press.key, key_char, press.shift).map(|ch| ch.to_string())
    } else {
        None
    };
    typed.or_else(|| chord_text(press))
}

/// Клавиша редактора: для обычного набора без модификаторов команды — сначала символ раскладки ОС
/// (`key_char`), затем привязка, затем запасной печатный знак по имени клавиши. Путь через `press_in`
/// сохраняет приоритет диалогов и меню над редактором.
pub fn editor_key_text_with_char(
    press: Press<'_>,
    platform: bool,
    key_char: Option<&str>,
) -> Option<String> {
    if !press.ctrl
        && !press.alt
        && !platform
        && let Some(ch) = layout_char(press.key, key_char, press.shift)
    {
        return Some(ch.to_string());
    }
    chord_text(press).or_else(|| {
        if press.ctrl || press.alt || platform {
            None
        } else {
            typed_char(press.key, press.shift).map(|ch| ch.to_string())
        }
    })
}

/// Клавиша редактора без `key_char` (совместимость для модульных тестов).
pub fn editor_key_text(press: Press<'_>, platform: bool) -> Option<String> {
    editor_key_text_with_char(press, platform, None)
}

/// Первоначальный фокус можно запросить повторно; после его получения модальный слой
/// удерживает фокус своих кнопок. Это не заменяет полноценное восстановление фокуса.
pub fn should_focus_root(root_focused: bool, root_was_focused: bool, modal_open: bool) -> bool {
    !root_focused && (!root_was_focused || !modal_open)
}

/// Почему окно пока не должно завершать приложение по запросу модели.
/// Выход не отменяет незавершённую работу и не выбрасывает текст без проектные правила.
pub fn quit_block_reason(dialog_open: bool, editor_dirty: bool, open_jobs: usize) -> Option<&'static str> {
    if dialog_open {
        Some("сначала ответьте на открытый вопрос")
    } else if editor_dirty {
        Some("сначала сохраните или закройте изменённый файл")
    } else if open_jobs > 0 {
        Some("сначала дождитесь завершения или отмените задачи")
    } else {
        None
    }
}

/// Сколько миллисекунд второй клик ещё считается «двойным».
/// Число — привычка платформ (Windows по умолчанию 500 мс, GTK 400); берём меньшее: случайный двойной
/// клик по чужой строке заметнее, чем медленное открытие каталога.
pub const DOUBLE_CLICK_MS: u64 = 400;

/// `Tab` без модификаторов — переключатель панелей. Отдельной функцией, потому что клавишу приходится
/// ловить в перехвате до привязок (`Root` вешает `Tab` на переход фокуса): правило «какая клавиша
/// наша» должно быть видно и проверяться без окна.
pub fn is_pane_switch(key: &str, control: bool, alt: bool, shift: bool, platform: bool) -> bool {
    key == "tab" && !control && !alt && !shift && !platform
}

/// `Tab` в редакторе и `Shift+Tab` идут в модель как отступ/обратный отступ.
/// Управляющие сочетания остаются привязкам и системе.
pub fn editor_tab_key(key: &str, control: bool, alt: bool, shift: bool, platform: bool) -> Option<&'static str> {
    if key != "tab" || control || alt || platform {
        None
    } else if shift {
        Some("shift-tab")
    } else {
        Some("tab")
    }
}

/// Второй ли это клик по той же строке: тогда строка открывается, как по `Enter`. `previous_row` —
/// строка прошлого клика, `elapsed_ms` — сколько прошло. Клик по другой строке всегда одиночный.
pub fn is_double_click(previous_row: Option<usize>, row: usize, elapsed_ms: u64) -> bool {
    previous_row == Some(row) && elapsed_ms <= DOUBLE_CLICK_MS
}

/// Строка под курсором мыши: `y` — координата внутри списка, `row_height` — высота
/// строки, `first_visible` — первая нарисованная строка. Клик вне реально видимого
/// списка не выбирает соседнюю строку.
pub fn click_row(
    y: f32,
    row_height: f32,
    first_visible: usize,
    visible_rows: usize,
    total_rows: usize,
) -> Option<usize> {
    if total_rows == 0 || visible_rows == 0 || row_height <= 0.0 || y < 0.0 {
        return None;
    }
    let offset = (y / row_height).floor() as usize;
    if offset >= visible_rows {
        return None;
    }
    let index = first_visible.saturating_add(offset);
    (index < total_rows).then_some(index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tn_core::command::Command;
    use tn_core::keys::{Chord, KeyMap};

    fn command_for(press: Press<'_>) -> Option<Command> {
        let text = chord_text(press)?;
        let chord = Chord::parse(&text)?;
        KeyMap::default_map().command_for(&chord)
    }

    #[test]
    fn tab_is_the_pane_switch_and_shift_tab_is_not() {
        assert!(is_pane_switch("tab", false, false, false, false));
        assert!(
            !is_pane_switch("tab", false, false, true, false),
            "Shift+Tab — это не переключатель панелей"
        );
        assert!(!is_pane_switch("tab", true, false, false, false), "Ctrl+Tab — вкладки");
        assert!(!is_pane_switch("enter", false, false, false, false));
    }

    #[test]
    fn editor_intercepts_only_tab_and_shift_tab_without_other_modifiers() {
        assert_eq!(editor_tab_key("tab", false, false, false, false), Some("tab"));
        assert_eq!(editor_tab_key("tab", false, false, true, false), Some("shift-tab"));
        assert_eq!(editor_tab_key("tab", true, false, false, false), None);
        assert_eq!(editor_tab_key("tab", false, true, true, false), None);
        assert_eq!(editor_tab_key("tab", false, false, false, true), None);
        assert_eq!(editor_tab_key("enter", false, false, false, false), None);
    }

    #[test]
    fn a_typed_key_gives_a_character_and_not_a_binding_name() {
        // Поле поиска в окне просмотра печатает символ, а не имя клавиши:
        // `shift-a` — это `A` для поля и привязка для карты клавиш.
        assert_eq!(typed_char("a", false), Some('a'));
        assert_eq!(typed_char("a", true), Some('A'));
        assert_eq!(typed_char("я", false), Some('я'));
        assert_eq!(typed_char("я", true), Some('Я'));
        assert_eq!(typed_char(" ", false), Some(' '));
        assert_eq!(typed_char("space", false), Some(' '));
        assert_eq!(typed_char("-", false), Some('-'));
        for ch in ['.', ',', ':', ';', '_', '=', '(', ')', '[', ']', '"', '\''] {
            assert_eq!(typed_char(&ch.to_string(), false), Some(ch));
        }
        assert_eq!(typed_char("left", false), None, "стрелка не печатается");
        assert_eq!(typed_char("f3", false), None);
        assert_eq!(typed_char("escape", false), None);
        assert_eq!(typed_char("", false), None);
    }

    #[test]
    fn overlays_keep_keyboard_priority_over_text_windows_and_use_layout_symbols() {
        assert_eq!(
            layered_key_text(Press::new("3", false, false, true), false, Some(":"), true).as_deref(),
            Some(":"),
            "текстовый диалог получает символ раскладки вместо имени сочетания"
        );
        assert_eq!(
            layered_key_text(Press::new("tab", false, false, false), false, Some("\\t"), true).as_deref(),
            Some("tab"),
            "именованная клавиша остаётся командой слоя"
        );
        assert_eq!(
            layered_key_text(Press::new("3", false, false, true), false, Some(":"), false).as_deref(),
            Some("shift-3"),
            "экран захвата привязки сохраняет chord, а не вводит ':'"
        );
        assert_eq!(
            layered_key_text(Press::new("3", true, false, false), false, Some("#"), true).as_deref(),
            Some("ctrl-3"),
            "Ctrl-модификатор не превращается в текст"
        );
        assert_eq!(
            layered_key_text(Press::new("3", false, false, false), true, Some("3"), true),
            None,
            "платформенный модификатор не должен превращаться в голую цифру"
        );
    }

    #[test]
    fn modal_controls_keep_focus_after_initial_window_focus() {
        assert!(should_focus_root(false, false, true), "первоначальный фокус");
        assert!(!should_focus_root(true, true, true));
        assert!(!should_focus_root(false, true, true), "кнопка диалога не теряет фокус");
        assert!(should_focus_root(false, true, false), "после закрытия возврат в окно");
    }

    #[test]
    fn editor_punctuation_reaches_the_layered_key_path_without_claiming_shortcuts() {
        for ch in ['.', ',', ':', ';', '_', '=', '(', ')', '[', ']', '"', '\''] {
            let key = ch.to_string();
            assert_eq!(editor_key_text(Press::new(&key, false, false, false), false), Some(key));
        }
        assert_eq!(editor_key_text(Press::new(".", true, false, false), false), None);
        assert_eq!(editor_key_text(Press::new(".", false, true, false), false), None);
        assert_eq!(editor_key_text(Press::new(".", false, false, false), true), None);
        assert_eq!(editor_key_text(Press::new("f5", false, false, false), false).as_deref(), Some("f5"));
        assert_eq!(editor_key_text(Press::new("x", true, false, false), false).as_deref(), Some("ctrl-x"));
        assert_eq!(editor_key_text(Press::new("left", false, false, false), false).as_deref(), Some("left"));
        assert_eq!(
            editor_key_text_with_char(Press::new("3", false, false, true), false, Some("#")).as_deref(),
            Some("#"),
            "Shift+3 по US-раскладке даёт '#', а не 'shift-3'"
        );
        assert_eq!(
            editor_key_text_with_char(Press::new("3", false, false, true), false, Some("№")).as_deref(),
            Some("№"),
            "Shift+3 по русской раскладке даёт '№'"
        );
        assert_eq!(
            editor_key_text_with_char(Press::new("+", false, false, false), false, Some("+")).as_deref(),
            Some("+"),
            "'+' в редакторе печатается как '+', а не уходит в 'num+'"
        );
        assert_eq!(
            editor_key_text_with_char(Press::new("tab", false, false, true), false, Some("\t")).as_deref(),
            Some("shift-tab"),
            "именованная клавиша сохраняет привязку даже при наличии key_char"
        );
    }

    #[test]
    fn exit_waits_for_questions_unsaved_text_and_jobs() {
        assert!(quit_block_reason(true, false, 0).is_some());
        assert!(quit_block_reason(false, true, 0).is_some());
        assert!(quit_block_reason(false, false, 1).is_some());
        assert_eq!(quit_block_reason(false, false, 0), None);
    }

    #[test]
    fn a_second_click_on_the_same_row_opens_it() {
        // Живая машина: двойной клик по каталогу ничего не открывал — двойного
        // клика в окне не было вовсе, только одиночный.
        assert!(is_double_click(Some(3), 3, 0));
        assert!(is_double_click(Some(3), 3, DOUBLE_CLICK_MS), "на границе — ещё двойной");
        assert!(
            !is_double_click(Some(3), 3, DOUBLE_CLICK_MS + 1),
            "медленный второй клик — уже одиночный"
        );
        assert!(
            !is_double_click(Some(3), 4, 10),
            "по другой строке — одиночный, даже мгновенный"
        );
        assert!(!is_double_click(None, 3, 10), "первый клик двойным не бывает");
    }

    #[test]
    fn function_keys_reach_the_same_commands_as_the_tui() {
        assert_eq!(command_for(Press::new("f5", false, false, false)), Some(Command::Copy));
        assert_eq!(command_for(Press::new("f8", false, false, false)), Some(Command::Delete));
        assert_eq!(
            command_for(Press::new("delete", false, false, true)),
            Some(Command::DeletePermanent),
            "Shift+Delete — окончательное удаление"
        );
        assert_eq!(
            command_for(Press::new("f10", false, false, true)),
            Some(Command::ContextMenu)
        );
        // `Ctrl+Shift+F1` — эскизы, а не краткий вид: Shift обязан дойти до карты.
        assert_eq!(
            command_for(Press::new("f1", true, false, true)),
            Some(Command::ViewThumbnails)
        );
        assert_eq!(
            command_for(Press::new("f1", true, false, false)),
            Some(Command::ViewBrief)
        );
    }

    #[test]
    fn the_new_m3_keys_reach_their_commands_in_the_window() {
        // Отмена, вес каталога и выделение диапазона набираются в окне теми же
        // строками, что и в протоколе: одна карта привязок на GUI и TUI (I9).
        // `Ctrl+Z` файловой команды больше не значит: файловая отмена снесена (`FM-76`),
        // отмена правки живёт в окне `F4` своей веткой.
        assert_eq!(command_for(Press::new("z", true, false, false)), None);
        assert_eq!(
            command_for(Press::new(" ", false, false, false)),
            Some(Command::ToggleMarkStay),
            "пробел — отметка без сдвига курсора"
        );
        assert_eq!(
            command_for(Press::new("down", false, false, true)),
            Some(Command::MarkDownExtend)
        );
        assert_eq!(
            command_for(Press::new("up", false, false, true)),
            Some(Command::MarkUpExtend)
        );
    }

    #[test]
    fn letters_with_modifiers_use_the_shared_map() {
        // «k» с Ctrl и Shift — экран настройки клавиш, как в KEYS.md.
        assert_eq!(
            chord_text(Press::new("k", true, false, true)).as_deref(),
            Some("ctrl-shift-k")
        );
        assert_eq!(
            command_for(Press::new("k", true, false, true)),
            Some(Command::KeySettings)
        );
        // Регистр нажатия не важен: платформа может дать «K».
        assert_eq!(
            chord_text(Press::new("K", true, false, true)).as_deref(),
            Some("ctrl-shift-k")
        );
    }

    #[test]
    fn unbound_and_unknown_keys_are_not_swallowed() {
        assert_eq!(chord_text(Press::new("media-play-pause", false, false, false)), None);
        assert_eq!(chord_text(Press::new("", false, false, false)), None);
        assert_eq!(command_for(Press::new("f24", false, false, false)), None);
        assert_eq!(command_for(Press::new("pageup", false, false, false)), Some(Command::PageUp));
    }

    #[test]
    fn clicking_a_row_lands_inside_the_list_and_the_pane() {
        // Пять строк по 20 пикселей, видны три начиная с седьмой.
        assert_eq!(click_row(0.0, 20.0, 7, 3, 100), Some(7));
        assert_eq!(click_row(41.0, 20.0, 7, 3, 100), Some(9));
        // Ниже списка — попадания нет; последняя строка не активируется случайно.
        assert_eq!(click_row(500.0, 20.0, 7, 3, 10), None);
        assert_eq!(click_row(60.0, 20.0, 7, 3, 10), None, "точно под последней строкой");
        assert_eq!(click_row(0.0, 20.0, 0, 3, 0), None, "пустой каталог");
        assert_eq!(click_row(0.0, 0.0, 0, 3, 5), None, "нулевая высота строки");
    }
}
