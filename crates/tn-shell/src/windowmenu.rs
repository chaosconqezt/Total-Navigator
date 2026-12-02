//! Меню под заголовком окна правки и окна просмотра: показ и нажатие.
//! Данные меню — в ядре (`tn_core::winmenu`), здесь две вещи: собрать подписи из состояния
//! (кодировка, концы строк, режим, follow) и нажать пункт. Нажатие идёт **тем же путём, что
//! клавиша** (`Сохранить` жмёт `f2`), поэтому меню не может разъехаться с картой клавиш.

use crate::{Outcome, Shell};
use tn_core::winmenu::{WindowEntry, WindowKind};

/// Пункт меню окна, готовый к показу: подпись уже собрана.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowMenuItem {
    pub label: String,
    /// Клавиша или идентификатор двери, которую жмёт пункт. У `✗` — пусто.
    pub chord: String,
    /// Пункта у нас пока нет: показывается с `✗` и не нажимается.
    pub missing: bool,
    /// Пункт-разделитель: подписи нет, нажимать нечего.
    pub separator: bool,
    /// Подпись собрана из состояния (`Кодировка: Windows-1251`) — только показ.
    pub state: bool,
}

/// Раздел меню окна, готовый к показу.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowMenuView {
    pub id: &'static str,
    pub title: &'static str,
    pub items: Vec<WindowMenuItem>,
}

impl Shell {
    /// Меню окна: подписи `State` собираются здесь, в момент показа.
    pub fn window_menus(&self, kind: WindowKind) -> Vec<WindowMenuView> {
        tn_core::winmenu::menus(kind)
            .iter()
            .map(|menu| WindowMenuView {
                id: menu.id,
                title: menu.title,
                items: menu
                    .entries
                    .iter()
                    .map(|entry| match *entry {
                        WindowEntry::Key { label, chord } => WindowMenuItem {
                            label: label.to_string(),
                            chord: chord.to_string(),
                            missing: false,
                            separator: false,
                            state: false,
                        },
                        WindowEntry::Action { label, id } => WindowMenuItem {
                            label: label.to_string(),
                            chord: id.to_string(),
                            missing: false,
                            separator: false,
                            state: false,
                        },
                        WindowEntry::State { title, id } => WindowMenuItem {
                            label: format!("{title}: {}", self.window_state_value(kind, id)),
                            chord: String::new(),
                            missing: false,
                            separator: false,
                            state: true,
                        },
                        WindowEntry::Missing { label, chord } => WindowMenuItem {
                            label: label.to_string(),
                            chord: chord.to_string(),
                            missing: true,
                            separator: false,
                            state: false,
                        },
                        WindowEntry::Separator => WindowMenuItem {
                            label: String::new(),
                            chord: String::new(),
                            missing: false,
                            separator: true,
                            state: false,
                        },
                    })
                    .collect(),
            })
            .collect()
    }

    /// Какой раздел меню открыт у окна: номер в списке `winmenu::menus(kind)`. Живёт в модели, а не в
    /// окне (I16): тогда `editor menu open 3` из протокола и клик в окне — одно и то же.
    pub fn window_menu_section(&self, kind: WindowKind) -> usize {
        let open = match kind {
            WindowKind::Editor => self.window_menu_open[0],
            WindowKind::Viewer => self.window_menu_open[1],
        };
        open.min(tn_core::winmenu::menus(kind).len().saturating_sub(1))
    }

    /// Открыть раздел меню по номеру: клик по названию раздела в окне.
    pub fn window_menu_open_section(&mut self, kind: WindowKind, index: usize) -> Outcome {
        let count = tn_core::winmenu::menus(kind).len();
        if index >= count {
            return Outcome::Error(format!("menu-section-out-of-range: {index} (0..{count})"));
        }
        match kind {
            WindowKind::Editor => self.window_menu_open[0] = index,
            WindowKind::Viewer => self.window_menu_open[1] = index,
        }
        Outcome::Done
    }

    /// Меню окна, открытым разделом и его пунктами — для окна и протокола.
    pub fn window_menu_open_json(&self, kind: WindowKind) -> serde_json::Value {
        let menus = self.window_menus(kind);
        let open = self.window_menu_section(kind);
        let Some(menu) = menus.get(open) else {
            return serde_json::Value::Null;
        };
        serde_json::json!({
            "open": open,
            "sections": menus.iter().map(|menu| menu.title).collect::<Vec<_>>(),
            "id": menu.id,
            "title": menu.title,
            "items": menu.items.iter().map(|item| serde_json::json!({
                "label": item.label,
                "chord": item.chord,
                "missing": item.missing,
                "separator": item.separator,
                "state": item.state,
            })).collect::<Vec<_>>(),
        })
    }

    /// Нажать пункт меню окна: раздел по имени, пункт по номеру в разделе. Номер считается по всем
    /// строкам раздела, включая разделители — ровно так, как их видит человек в меню.
    pub fn window_menu_choose(
        &mut self,
        kind: WindowKind,
        section: &str,
        index: usize,
    ) -> Outcome {
        let Some(menu) = tn_core::winmenu::menus(kind)
            .iter()
            .find(|menu| menu.id == section)
        else {
            return Outcome::Error(format!("unknown-menu-section: {section}"));
        };
        let Some(entry) = menu.entries.get(index) else {
            return Outcome::Error(format!("menu-index-out-of-range: {index}"));
        };
        match *entry {
            // Клавиша — та же дверь, что у человека: никакой второй логики.
            WindowEntry::Key { chord, .. } => self.press(chord),
            WindowEntry::Action { id, .. } => self.window_action(id),
            // Пункт-состояние только показывает: нажимать в нём нечего.
            WindowEntry::State { .. } => Outcome::Done,
            WindowEntry::Missing { label, .. } => {
                Outcome::Error(format!("menu-missing: {label}"))
            }
            WindowEntry::Separator => Outcome::Error("menu-separator".to_string()),
        }
    }

    /// Пункт меню без клавиши: `transform sort`, `md bold`.
    pub fn window_action(&mut self, id: &str) -> Outcome {
        let Some((head, tail)) = id.split_once(' ') else {
            return Outcome::Error(format!("unknown-menu-action: {id}"));
        };
        match head {
            "transform" => match tn_core::transform::Transform::parse(tail) {
                Some(kind) => self.editor_transform(kind),
                None => Outcome::Error(format!("unknown-transform: {tail}")),
            },
            "md" => match tn_core::markdown::MdMark::parse(tail) {
                Some(mark) => self.editor_md(mark),
                None => Outcome::Error(format!("unknown-mark: {tail}")),
            },
            // Справка окна: `help keys` — клавиши, `help markdown` — шпаргалка.
            // Обе живут в окне просмотра: правка под ними остаётся на месте.
            "help" => match tn_core::help::Sheet::parse(tail) {
                Some(sheet) => self.open_sheet(sheet),
                None => Outcome::Error(format!("unknown-sheet: {tail}")),
            },
            _ => Outcome::Error(format!("unknown-menu-action: {id}")),
        }
    }

    /// Значение для подписи `State`: то, что видно в окне прямо сейчас.
    fn window_state_value(&self, kind: WindowKind, id: &str) -> String {
        match (kind, id) {
            (WindowKind::Editor, "encoding") => self
                .editor
                .as_ref()
                .map(|editor| editor.encoding().label().to_string())
                .unwrap_or_else(|| "—".to_string()),
            (WindowKind::Viewer, "encoding") => self
                .viewer
                .as_ref()
                .map(|viewer| viewer.encoding().label().to_string())
                .unwrap_or_else(|| "—".to_string()),
            (WindowKind::Editor, "eol") => self
                .editor
                .as_ref()
                .map(|editor| editor.line_ending().label().to_string())
                .unwrap_or_else(|| "—".to_string()),
            (WindowKind::Editor, "mode") => {
                if self.editor_read_only() {
                    "только чтение".to_string()
                } else {
                    "запись".to_string()
                }
            }
            (WindowKind::Viewer, "mode") => match self.viewer.as_ref() {
                Some(viewer) if viewer.is_image() => "картинка".to_string(),
                Some(viewer) if viewer.binary() => "hex".to_string(),
                Some(viewer) if viewer.raw() => "исходник".to_string(),
                Some(_) => "текст".to_string(),
                None => "—".to_string(),
            },
            (_, "wrap") => {
                if self.text_wrap {
                    "включён".to_string()
                } else {
                    "выключен".to_string()
                }
            }
            // Статистика — те же цифры, что в двери `view stats`.
            (WindowKind::Viewer, "stats") => self
                .viewer_stats()
                .map(|stats| stats.label())
                .unwrap_or_else(|| "—".to_string()),
            (WindowKind::Viewer, "follow") => {
                if self.viewer_follow {
                    "включено".to_string()
                } else {
                    "выключено".to_string()
                }
            }
            (WindowKind::Editor, "check") => self
                .editor_check_label()
                .unwrap_or_else(|| "нет".to_string()),
            _ => "—".to_string(),
        }
    }

    /// Меню окна для `state`: разделы и пункты, включая `✗`. Пункты идут по порядку и с номерами:
    /// окно и протокол зовут `window_menu_choose(kind, section, index)` одним и тем же номером.
    pub fn window_menu_json(&self, kind: WindowKind) -> serde_json::Value {
        let sections: Vec<serde_json::Value> = self
            .window_menus(kind)
            .into_iter()
            .map(|menu| {
                let items: Vec<serde_json::Value> = menu
                    .items
                    .iter()
                    .map(|item| {
                        serde_json::json!({
                            "label": item.label,
                            "chord": item.chord,
                            "missing": item.missing,
                            "separator": item.separator,
                            "state": item.state,
                        })
                    })
                    .collect();
                serde_json::json!({
                    "id": menu.id,
                    "title": menu.title,
                    "items": items,
                })
            })
            .collect();
        serde_json::Value::Array(sections)
    }

    /// Строка меню под заголовком: названия разделов через два пробела.
    pub fn window_menu_bar(&self, kind: WindowKind) -> String {
        let open = self.window_menu_section(kind);
        self.window_menus(kind)
            .iter()
            .enumerate()
            .map(|(index, menu)| {
                if index == open {
                    format!("[{}]", menu.title)
                } else {
                    menu.title.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("  ")
    }

    /// Меню целиком текстом — для протокола и текстового экрана. Пункт, которого у нас нет, идёт с
    /// `✗` впереди, как в меню панелей: меню говорит правду дважды — и что пункт есть в блокноте, и
    /// что у нас он пуст.
    pub fn window_menu_text(&self, kind: WindowKind) -> String {
        let mut out = String::new();
        for menu in self.window_menus(kind) {
            out.push_str(menu.title);
            out.push('\n');
            for item in &menu.items {
                if item.separator {
                    continue;
                }
                let mark = if item.missing { "✗ " } else { "  " };
                let chord = chord_label(&item.chord);
                if chord.is_empty() {
                    out.push_str(&format!("{mark}{}\n", item.label));
                } else {
                    out.push_str(&format!("{mark}{:<34}{chord}\n", item.label));
                }
            }
        }
        out
    }

    /// Дочитывается ли хвост файла — то же, что видно в меню окна.
    pub fn viewer_following(&self) -> bool {
        self.viewer_follow
    }
}

/// Подпись клавиши по-человечески: `ctrl-shift-k` → `Ctrl+Shift+K`. Меню хранит клавишу в проводе
/// (`ctrl-s`), а человеку показывается надпись — одно место, где эта разница живёт.
pub(crate) fn chord_label(chord: &str) -> String {
    if chord.is_empty() {
        return String::new();
    }
    // Пункт без клавиши, но с дверью (`transform sort`) — подписывать нечего.
    if chord.contains(' ') {
        return String::new();
    }
    chord
        .split('-')
        .map(|part| match part {
            "ctrl" => "Ctrl".to_string(),
            "shift" => "Shift".to_string(),
            "alt" => "Alt".to_string(),
            "up" => "↑".to_string(),
            "down" => "↓".to_string(),
            "left" => "←".to_string(),
            "right" => "→".to_string(),
            "escape" | "esc" => "Esc".to_string(),
            "tab" => "Tab".to_string(),
            "enter" => "Enter".to_string(),
            "home" => "Home".to_string(),
            "end" => "End".to_string(),
            other => other.to_uppercase(),
        })
        .collect::<Vec<_>>()
        .join("+")
}

#[cfg(test)]
mod tests {
    use super::chord_label;

    #[test]
    fn a_chord_is_shown_the_way_people_write_it() {
        assert_eq!(chord_label("f2"), "F2");
        assert_eq!(chord_label("ctrl-s"), "Ctrl+S");
        assert_eq!(chord_label("ctrl-shift-k"), "Ctrl+Shift+K");
        assert_eq!(chord_label("alt-up"), "Alt+↑");
        assert_eq!(chord_label("escape"), "Esc");
        assert_eq!(chord_label("ctrl-/"), "Ctrl+/");
        // Дверь без клавиши подписи не имеет: пустая колонка, а не `TRANSFORM SORT`.
        assert_eq!(chord_label("transform sort"), "");
        assert_eq!(chord_label(""), "");
    }
}
