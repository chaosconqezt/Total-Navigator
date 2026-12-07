//! Меню под заголовком окна правки и окна просмотра: показ и нажатие.
//! Данные меню — в ядре (`tn_core::winmenu`), здесь две вещи: собрать подписи из состояния
//! (кодировка, концы строк, режим, follow, отметки `✓` переключателей) и нажать пункт. Нажатие
//! идёт **тем же путём, что клавиша** (`Сохранить` жмёт `f2`), поэтому меню не может разъехаться
//! с картой клавиш.

use crate::viewer::ViewerMode;
use crate::{Outcome, Shell};
use tn_core::command::Command;
use tn_core::menu::MenuLine;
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

/// Отметка переключателя в подписи: `✓ `, пока включён, иначе два пробела — чтобы неподвижные
/// пункты стояли на одной оси с отмеченными, как в «Виде» у Lister.
pub(crate) const TOGGLE_ON: &str = "✓ ";
pub(crate) const TOGGLE_OFF: &str = "  ";
/// Отметка «один из нескольких» (`●`, как кодовая страница у Lister) — та же ось, что у `✓`.
pub(crate) const RADIO_ON: &str = "● ";
pub(crate) const RADIO_OFF: &str = "  ";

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
                            chord: if matches!(label, "Поиск…" | "Найти…") {
                                self.shortcut_chord(Command::FindText)
                                    .unwrap_or_else(|| chord.to_string())
                            } else {
                                chord.to_string()
                            },
                            missing: false,
                            separator: false,
                            state: false,
                        },
                        // Дверь (`md bold`, `saveas`) — не клавиша: в колонке клавиши её нет.
                        // Раньше сюда клали `id`, и пункт «Сохранить как…» печатал `SAVEAS`:
                        // `chord_label` вычищает только подписи с пробелом, а `saveas` — одно слово.
                        WindowEntry::Action { label, .. } => WindowMenuItem {
                            label: label.to_string(),
                            chord: String::new(),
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
                        // Клавишу Lister (`1`…`5`) показываем в колонке; без неё — дверь, которую
                        // `chord_label` не подписывает (в ней пробел).
                        WindowEntry::Radio { label, chord, id } => WindowMenuItem {
                            label: format!(
                                "{}{label}",
                                if self.window_radio_on(kind, id) {
                                    RADIO_ON
                                } else {
                                    RADIO_OFF
                                }
                            ),
                            chord: if chord.is_empty() {
                                id.to_string()
                            } else {
                                chord.to_string()
                            },
                            missing: false,
                            separator: false,
                            state: false,
                        },
                        WindowEntry::Toggle { label, chord, id } => WindowMenuItem {
                            label: format!(
                                "{}{label}",
                                if self.window_toggle_on(kind, id) {
                                    TOGGLE_ON
                                } else {
                                    TOGGLE_OFF
                                }
                            ),
                            chord: chord.to_string(),
                            missing: false,
                            separator: false,
                            state: false,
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

    /// Открыть раздел меню по номеру: клик по названию раздела в окне, `←`/`→`, `view menu open N`.
    /// Меню при этом раскрыто, клавиатурного курсора нет — его ставит стрелка или мышь.
    pub fn window_menu_open_section(&mut self, kind: WindowKind, index: usize) -> Outcome {
        let count = tn_core::winmenu::menus(kind).len();
        if index >= count {
            return Outcome::Error(format!("menu-section-out-of-range: {index} (0..{count})"));
        }
        self.window_menu_open[kind.index()] = index;
        self.window_menu_shown[kind.index()] = true;
        self.window_menu_item[kind.index()] = None;
        Outcome::Done
    }

    /// Раскрыто ли выпадающее меню окна (в окне `F3`/`F4`; текстовый экран показывает только полосу).
    pub fn window_menu_is_open(&self, kind: WindowKind) -> bool {
        self.window_menu_shown[kind.index()]
    }

    /// Клавиатурный курсор раскрытого меню: номер строки раздела, `None` — курсора нет.
    pub fn window_menu_item(&self, kind: WindowKind) -> Option<usize> {
        self.window_menu_item[kind.index()]
    }

    /// Свернуть меню окна: `Esc`, повторный `F10`, выбор пункта — как в TC.
    pub fn window_menu_close(&mut self, kind: WindowKind) -> Outcome {
        self.window_menu_shown[kind.index()] = false;
        self.window_menu_item[kind.index()] = None;
        Outcome::Done
    }

    /// `F10`: раскрыть текущий раздел или свернуть уже раскрытый.
    pub fn window_menu_toggle(&mut self, kind: WindowKind) -> Outcome {
        if self.window_menu_is_open(kind) {
            self.window_menu_close(kind)
        } else {
            let section = self.window_menu_section(kind);
            self.window_menu_open_section(kind, section)
        }
    }

    /// Можно ли встать на строку раздела: всё, кроме `✗`, разделителей и подписей-состояний.
    fn window_menu_selectable(&self, kind: WindowKind, index: usize) -> bool {
        tn_core::winmenu::menus(kind)[self.window_menu_section(kind)]
            .entries
            .get(index)
            .is_some_and(|entry| {
                matches!(
                    entry,
                    WindowEntry::Key { .. }
                        | WindowEntry::Action { .. }
                        | WindowEntry::Toggle { .. }
                        | WindowEntry::Radio { .. }
                )
            })
    }

    /// Мышь наведена на строку раскрытого меню: курсор — на неё (`menu_select` меню панелей).
    pub fn window_menu_select(&mut self, kind: WindowKind, index: usize) -> Outcome {
        if !self.window_menu_is_open(kind) {
            return Outcome::Error("menu-closed".to_string());
        }
        if self.window_menu_selectable(kind, index) {
            self.window_menu_item[kind.index()] = Some(index);
            Outcome::Done
        } else {
            Outcome::Error(format!("menu-not-selectable: {index}"))
        }
    }

    /// `↑`/`↓`: соседний выбираемый пункт по кругу; `✗`, разделители и подписи пропускаются.
    pub fn window_menu_step(&mut self, kind: WindowKind, delta: isize) -> Outcome {
        if !self.window_menu_is_open(kind) {
            return Outcome::Error("menu-closed".to_string());
        }
        let entries = tn_core::winmenu::menus(kind)[self.window_menu_section(kind)].entries;
        let selectable: Vec<usize> = (0..entries.len())
            .filter(|index| self.window_menu_selectable(kind, *index))
            .collect();
        if selectable.is_empty() {
            return Outcome::Error("menu-nothing-to-select".to_string());
        }
        let position = self
            .window_menu_item(kind)
            .and_then(|current| selectable.iter().position(|index| *index == current))
            .map_or(if delta > 0 { -1 } else { 0 }, |position| position as isize);
        let next = (position + delta).rem_euclid(selectable.len() as isize) as usize;
        self.window_menu_item[kind.index()] = Some(selectable[next]);
        Outcome::Done
    }

    /// `←`/`→`: соседний раздел по кругу, меню остаётся раскрытым, курсор снимается.
    pub fn window_menu_section_step(&mut self, kind: WindowKind, delta: isize) -> Outcome {
        if !self.window_menu_is_open(kind) {
            return Outcome::Error("menu-closed".to_string());
        }
        let count = tn_core::winmenu::menus(kind).len();
        let next =
            (self.window_menu_section(kind) as isize + delta).rem_euclid(count as isize) as usize;
        self.window_menu_open_section(kind, next)
    }

    /// `Enter`: выполнить пункт под курсором; меню сворачивается, как после клика.
    pub fn window_menu_run(&mut self, kind: WindowKind) -> Outcome {
        if !self.window_menu_is_open(kind) {
            return Outcome::Error("menu-closed".to_string());
        }
        let Some(item) = self.window_menu_item(kind) else {
            return Outcome::Error("menu-no-selection".to_string());
        };
        let section = tn_core::winmenu::menus(kind)[self.window_menu_section(kind)].id;
        self.window_menu_choose(kind, section, item)
    }

    /// Строки раскрытого раздела в форме выпадающего меню (`tn_core::menu::MenuLine`): меню панелей
    /// и меню окон рисует один компонент, поэтому подписи, клавиши, `✗` и выбор — одни и те же.
    pub fn window_menu_lines(&self, kind: WindowKind) -> Vec<MenuLine> {
        let section = self.window_menu_section(kind);
        let current = self.window_menu_item(kind);
        self.window_menus(kind)
            .get(section)
            .map(|menu| {
                menu.items
                    .iter()
                    .enumerate()
                    .map(|(index, item)| {
                        let key = chord_label(&item.chord);
                        let selectable = !item.missing && !item.separator && !item.state;
                        MenuLine {
                            text: item.label.clone(),
                            title: item.label.clone(),
                            key: (!key.is_empty()).then_some(key),
                            missing: item.missing,
                            marked: false,
                            selected: current == Some(index),
                            header: false,
                            selectable,
                            item: selectable.then_some(index),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Клавиши раскрытого меню конкретного окна: стрелки, `Enter`, `Esc`/`F10` — как у меню
    /// панелей (`I20`); остальное проходит в само окно. Просмотр и правка держат свои раскрывашки
    /// раздельно: раскрытое меню одного окна не перехватывает клавиши другого.
    pub(crate) fn press_in_window_menu_of(
        &mut self,
        kind: WindowKind,
        text: &str,
    ) -> Option<Outcome> {
        if !self.window_menu_is_open(kind) {
            return None;
        }
        match text {
            "up" => Some(self.window_menu_step(kind, -1)),
            "down" => Some(self.window_menu_step(kind, 1)),
            "left" => Some(self.window_menu_section_step(kind, -1)),
            "right" => Some(self.window_menu_section_step(kind, 1)),
            "enter" => Some(self.window_menu_run(kind)),
            "escape" | "f10" => Some(self.window_menu_close(kind)),
            _ => None,
        }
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
            "shown": self.window_menu_is_open(kind),
            "item": self.window_menu_item(kind),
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
    pub fn window_menu_choose(&mut self, kind: WindowKind, section: &str, index: usize) -> Outcome {
        let Some(menu) = tn_core::winmenu::menus(kind)
            .iter()
            .find(|menu| menu.id == section)
        else {
            return Outcome::Error(format!("unknown-menu-section: {section}"));
        };
        let Some(entry) = menu.entries.get(index) else {
            return Outcome::Error(format!("menu-index-out-of-range: {index}"));
        };
        // Меню сворачивается до выполнения пункта: `Esc` пункта «Выход» идёт в окно, а не в меню.
        self.window_menu_shown[kind.index()] = false;
        self.window_menu_item[kind.index()] = None;
        self.with_dialog_owner(crate::DialogOwner::Window(kind), |this| match *entry {
            // Клавиша — та же дверь, что у человека. Для «Поиск…» используется
            // основная привязка `FindText`, иначе меню отставало бы от настроек клавиш.
            WindowEntry::Key { label, chord } => {
                if matches!(label, "Поиск…" | "Найти…") {
                    let effective = this
                        .shortcut_chord(Command::FindText)
                        .unwrap_or_else(|| chord.to_string());
                    this.press_in(kind, &effective)
                } else {
                    this.press_in(kind, chord)
                }
            }
            WindowEntry::Action { id, .. } => this.window_action_for(kind, id),
            // Пункт-состояние только показывает: нажимать в нём нечего.
            WindowEntry::State { .. } => Outcome::Done,
            // Переключатель — та же клавиша, что у человека; отметку подпись возьмёт при показе.
            WindowEntry::Toggle { chord, .. } => this.press_in(kind, chord),
            // «Один из нескольких» — дверь протокола; отметку подпись берёт из состояния.
            WindowEntry::Radio { id, .. } => this.window_action(id),
            WindowEntry::Missing { label, .. } => Outcome::Error(format!("menu-missing: {label}")),
            WindowEntry::Separator => Outcome::Error("menu-separator".to_string()),
        })
    }

    /// Включён ли переключатель меню окна: одно состояние с окном, без второй копии.
    fn window_toggle_on(&self, kind: WindowKind, id: &str) -> bool {
        match (kind, id) {
            (_, "wrap") => self.text_wrap,
            // `✓` у «Режима чтения» — то же состояние, что рисует окно.
            (_, "reading") => self.reading_mode,
            (WindowKind::Viewer, "follow") => self.viewer_follow,
            (WindowKind::Viewer, "ansi") => self.viewer_ansi_enabled(),
            (WindowKind::Viewer, "raw") => self.viewer_raw_enabled(),
            // `F6`: текстовый курсор просмотра — пункт с `✓`, когда каретка включена.
            (WindowKind::Viewer, "cursor") => self
                .viewer
                .as_ref()
                .is_some_and(|viewer| viewer.cursor_on()),
            _ => false,
        }
    }

    /// Выбран ли пункт «один из нескольких»: кодировка просмотра — та, что выбрал человек
    /// (`●` стоит ровно на одном пункте: на «авто», пока выбора не было, иначе на выбранной странице).
    fn window_radio_on(&self, kind: WindowKind, id: &str) -> bool {
        if kind != WindowKind::Viewer {
            return false;
        }
        if let Some(name) = id.strip_prefix("mode ") {
            // Вид показа живёт в открытом просмотре; `auto` — и когда окна нет.
            return ViewerMode::parse(name) == Some(self.viewer_mode());
        }
        let Some(name) = id.strip_prefix("encoding ") else {
            return false;
        };
        match crate::viewer::parse_encoding_choice(name) {
            Some(None) => self.viewer_encoding.is_none(),
            Some(Some(encoding)) => self.viewer_encoding == Some(encoding),
            None => false,
        }
    }

    /// Пункт меню в конкретном окне: у `saveas` два адресата, и окно знает своё.
    pub fn window_action_for(&mut self, kind: WindowKind, id: &str) -> Outcome {
        match (kind, id) {
            (WindowKind::Editor, "open") => self.open_editor_open_dialog(),
            (WindowKind::Editor, "saveas") => self.open_editor_save_as(),
            (WindowKind::Editor, "step-prev") => self.editor_step_file(-1),
            (WindowKind::Editor, "step-next") => self.editor_step_file(1),
            (WindowKind::Editor, "find") => self.open_find(),
            (WindowKind::Editor, "replace") => self.open_replace(),
            (WindowKind::Viewer, "saveas") => self.open_save_view_as(),
            _ => self.window_action(id),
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
            // Кодировка просмотра: `encoding auto` — автоопределитель, `encoding Windows-1251` —
            // страница, `encoding list` — список всех декодеров («Другая кодировка»).
            "encoding" => {
                if tail == "list" {
                    self.open_encoding_list()
                } else {
                    self.viewer_set_encoding(tail)
                }
            }
            // «Сохранить как…» — диалог пути; сама запись — `view save-as <путь>`.
            "saveas" => self.open_save_view_as(),
            // Вид показа: `mode text`, `mode hex`, `mode auto` — та же дверь, что клавиши `1`…`5`.
            "mode" => self.viewer_set_mode(tail),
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
            // Авто называет то, что показано; выбранный из «Вида» — себя (`hex`, `двоичный`, `html`).
            (WindowKind::Viewer, "mode") => match self.viewer.as_ref() {
                Some(viewer) if viewer.mode() != ViewerMode::Auto => {
                    viewer.mode().label().to_string()
                }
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
                    out.push_str(&format!("{mark}{:<42}{chord}\n", item.label));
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
    // `ctrl--` — это `Ctrl` и клавиша «минус»: без замены пустой кусок между двумя дефисами
    // давал бы «Ctrl++».
    chord
        .replace("--", "-minus")
        .split('-')
        .map(|part| match part {
            "minus" => "-".to_string(),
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
    use super::{Command, WindowKind, chord_label};

    #[test]
    fn a_chord_is_shown_the_way_people_write_it() {
        assert_eq!(chord_label("f2"), "F2");
        assert_eq!(chord_label("ctrl-s"), "Ctrl+S");
        assert_eq!(chord_label("ctrl-shift-k"), "Ctrl+Shift+K");
        assert_eq!(chord_label("alt-up"), "Alt+↑");
        assert_eq!(chord_label("escape"), "Esc");
        assert_eq!(chord_label("ctrl-/"), "Ctrl+/");
        assert_eq!(chord_label("ctrl--"), "Ctrl+-", "минус под Ctrl");
        // Дверь без клавиши подписи не имеет: пустая колонка, а не `TRANSFORM SORT`.
        assert_eq!(chord_label("transform sort"), "");
        assert_eq!(chord_label(""), "");
    }

    #[test]
    fn a_rebound_find_shortcut_is_shown_in_both_text_window_menus() {
        let (mut shell, _path) = crate::tests::shell_with_editor("winmenu-find-rebind", b"text\n");
        let chord = tn_core::keys::Chord::parse("alt-f").expect("корректное сочетание");
        shell.map.rebind(Command::FindText, chord);
        assert!(shell.shortcut_matches(Command::FindText, "alt-f"));

        for kind in [WindowKind::Editor, WindowKind::Viewer] {
            let menu = shell.window_menus(kind);
            let search = menu
                .iter()
                .flat_map(|section| section.items.iter())
                .find(|item| item.label == "Поиск…" || item.label == "Найти…")
                .expect("пункт поиска");
            assert_eq!(search.chord, "alt-f", "меню {kind:?}");
        }
    }

    /// Дверь протокола не притворяется клавишей: в колонке клавиши вправе стоять только подписи
    /// вида `F2`, `Ctrl+Shift+K`, `Esc`, `↑`, `1`. Дверь (`saveas`, `transform sort`) — пустая.
    #[test]
    fn a_menu_door_is_not_printed_as_a_key() {
        let (shell, _path) = crate::tests::shell_with_editor("winmenu-door", b"b\n");
        for kind in [WindowKind::Editor, WindowKind::Viewer] {
            let text = shell.window_menu_text(kind);
            assert!(
                !text.contains("SAVEAS"),
                "в меню окна дверь притворяется клавишей:\n{text}"
            );
            for line in text.lines() {
                let Some(token) = line.split_whitespace().next_back() else {
                    continue;
                };
                // Настоящая подпись — короче, с цифрой, с `+` или со стрелкой. Слово из одних
                // латинских заглавных букв — это `id` двери, вылезший в колонку клавиши.
                let looks_like_door =
                    token.len() >= 3 && token.chars().all(|c| c.is_ascii_uppercase());
                assert!(
                    !looks_like_door,
                    "дверь в колонке клавиши: {line:?} — в меню окна {kind:?}"
                );
            }
        }
    }
}
