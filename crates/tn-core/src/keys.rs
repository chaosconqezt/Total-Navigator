//! Клавиши: разбор, подпись и совпадение с учётом раскладок (`KEYS.md` §1, I19).
//!
//! Три роли: разбор строки конфига (`ctrl-shift-f1`, `num+`) в `Chord`; подпись для
//! меню, тултипа и палитры — единственная во всём приложении; совпадение — какой
//! `Chord` соответствует нажатию в активной раскладке.
//!
//! Совпадение: буквы — по метке клавиши, нелатинская раскладка откатывается к
//! латинскому символу той же физической клавиши (с русской `с` — это `Ctrl+C`); цифры
//! верхнего ряда — по позиции; цифровой блок равен основным; `Caps`/`Num Lock` не
//! влияют; мёртвые клавиши не совпадают ни с чем (сюда они не доходят).

use std::collections::HashMap;

use crate::command::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Char(char),
    F(u8),
    Enter,
    Escape,
    Tab,
    Backspace,
    Insert,
    Delete,
    Home,
    End,
    PageUp,
    PageDown,
    Up,
    Down,
    Left,
    Right,
    Space,
    Plus,
    Minus,
    Star,
    Slash,
}

impl Key {
    fn from_name(name: &str) -> Option<Self> {
        let key = match name {
            "enter" => Key::Enter,
            "escape" | "esc" => Key::Escape,
            "tab" => Key::Tab,
            "backspace" => Key::Backspace,
            "insert" | "ins" => Key::Insert,
            "delete" | "del" => Key::Delete,
            "home" => Key::Home,
            "end" => Key::End,
            "pageup" | "pgup" => Key::PageUp,
            "pagedown" | "pgdn" => Key::PageDown,
            "up" => Key::Up,
            "down" => Key::Down,
            "left" => Key::Left,
            "right" => Key::Right,
            "space" => Key::Space,
            "num+" | "+" => Key::Plus,
            "num-" | "-" => Key::Minus,
            "num*" | "*" => Key::Star,
            "num/" | "/" => Key::Slash,
            _ => {
                if let Some(number) = name.strip_prefix('f')
                    && let Ok(index) = number.parse::<u8>()
                    && (1..=24).contains(&index)
                {
                    return Some(Key::F(index));
                }
                let mut chars = name.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) if !c.is_control() => Key::Char(c.to_uppercase().next().unwrap_or(c)),
                    _ => return None,
                }
            }
        };
        Some(key)
    }

    fn label(self) -> String {
        match self {
            Key::Char(c) => c.to_uppercase().to_string(),
            Key::F(number) => format!("F{number}"),
            Key::Enter => "Enter".to_string(),
            Key::Escape => "Esc".to_string(),
            Key::Tab => "Tab".to_string(),
            Key::Backspace => "Backspace".to_string(),
            Key::Insert => "Insert".to_string(),
            Key::Delete => "Delete".to_string(),
            Key::Home => "Home".to_string(),
            Key::End => "End".to_string(),
            Key::PageUp => "PageUp".to_string(),
            Key::PageDown => "PageDown".to_string(),
            Key::Up => "Up".to_string(),
            Key::Down => "Down".to_string(),
            Key::Left => "Left".to_string(),
            Key::Right => "Right".to_string(),
            Key::Space => "Space".to_string(),
            Key::Plus => "Num +".to_string(),
            Key::Minus => "Num -".to_string(),
            Key::Star => "Num *".to_string(),
            Key::Slash => "Num /".to_string(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    pub key: Key,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Chord {
    pub fn plain(key: Key) -> Self {
        Self {
            key,
            ctrl: false,
            alt: false,
            shift: false,
        }
    }

    pub fn ctrl(key: Key) -> Self {
        Self {
            ctrl: true,
            ..Self::plain(key)
        }
    }

    /// Разбор строки конфига. `None` — неизвестная клавиша: строку не выдумываем,
    /// конфиг с такой записью считается ошибочным на этапе загрузки.
    pub fn parse(text: &str) -> Option<Self> {
        let mut rest = text.trim().to_ascii_lowercase();
        let mut ctrl = false;
        let mut alt = false;
        let mut shift = false;

        loop {
            if let Some(tail) = rest.strip_prefix("ctrl-") {
                ctrl = true;
                rest = tail.to_string();
            } else if let Some(tail) = rest.strip_prefix("alt-") {
                alt = true;
                rest = tail.to_string();
            } else if let Some(tail) = rest.strip_prefix("shift-") {
                shift = true;
                rest = tail.to_string();
            } else if let Some(tail) = rest.strip_prefix("super-") {
                // Super/Win в первой версии не используется, но разбор не падает.
                rest = tail.to_string();
            } else {
                break;
            }
        }

        let key = Key::from_name(&rest)?;
        Some(Self {
            key,
            ctrl,
            alt,
            shift,
        })
    }

    /// Машинная запись для файлов настроек: `ctrl-shift-c`, `f5`, `num+`.
    /// Обратна `Chord::parse` — в отличие от `label`, которая для человека.
    pub fn id(self) -> String {
        let mut text = String::new();
        if self.ctrl {
            text.push_str("ctrl-");
        }
        if self.alt {
            text.push_str("alt-");
        }
        if self.shift {
            text.push_str("shift-");
        }
        let key = match self.key {
            Key::Char(c) => c.to_lowercase().to_string(),
            Key::F(number) => format!("f{number}"),
            Key::Enter => "enter".to_string(),
            Key::Escape => "escape".to_string(),
            Key::Tab => "tab".to_string(),
            Key::Backspace => "backspace".to_string(),
            Key::Insert => "insert".to_string(),
            Key::Delete => "delete".to_string(),
            Key::Home => "home".to_string(),
            Key::End => "end".to_string(),
            Key::PageUp => "pageup".to_string(),
            Key::PageDown => "pagedown".to_string(),
            Key::Up => "up".to_string(),
            Key::Down => "down".to_string(),
            Key::Left => "left".to_string(),
            Key::Right => "right".to_string(),
            Key::Space => "space".to_string(),
            Key::Plus => "num+".to_string(),
            Key::Minus => "num-".to_string(),
            Key::Star => "num*".to_string(),
            Key::Slash => "num/".to_string(),
        };
        text.push_str(&key);
        text
    }

    /// Единственная подпись во всём приложении: `Ctrl+Shift+F1`, `Num +`, `F5`.
    pub fn label(self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.alt {
            parts.push("Alt".to_string());
        }
        if self.shift {
            parts.push("Shift".to_string());
        }
        parts.push(self.key.label());
        parts.join("+")
    }
}

/// ЙЦУКЕН → US QWERTY по позиции клавиши. Нужно, чтобы `Ctrl+С` на русской
/// раскладке означал `Ctrl+C`, а не «ничего».
const RU_POSITIONS: &[(char, char)] = &[
    ('й', 'q'), ('ц', 'w'), ('у', 'e'), ('к', 'r'), ('е', 't'), ('н', 'y'),
    ('г', 'u'), ('ш', 'i'), ('щ', 'o'), ('з', 'p'), ('х', '['), ('ъ', ']'),
    ('ф', 'a'), ('ы', 's'), ('в', 'd'), ('а', 'f'), ('п', 'g'), ('р', 'h'),
    ('о', 'j'), ('л', 'k'), ('д', 'l'), ('ж', ';'), ('э', '\''),
    ('я', 'z'), ('ч', 'x'), ('с', 'c'), ('м', 'v'), ('и', 'b'), ('т', 'n'),
    ('ь', 'm'), ('б', ','), ('ю', '.'), ('ё', '`'),
];

/// Какой `Chord` соответствует нажатию. `typed` — то, что напечатала клавиша в
/// активной раскладке; раскладки с не-латиницей откатываются по позиции.
pub fn resolve_typed(typed: char, ctrl: bool, alt: bool, shift: bool) -> Chord {
    let symbol = match typed {
        '+' => Some(Key::Plus),
        '-' => Some(Key::Minus),
        '*' => Some(Key::Star),
        '/' => Some(Key::Slash),
        ' ' => Some(Key::Space),
        _ => None,
    };

    if let Some(key) = symbol {
        // Неявный Shift для символов не считается: `Ctrl++` совпадает при любой
        // раскладке, где `+` требует Shift.
        return Chord {
            key,
            ctrl,
            alt,
            shift: false,
        };
    }

    if typed.is_ascii_alphanumeric() {
        return Chord {
            key: Key::Char(typed.to_ascii_uppercase()),
            ctrl,
            alt,
            shift,
        };
    }

    if typed.is_ascii() {
        return Chord {
            key: Key::Char(typed.to_ascii_uppercase()),
            ctrl,
            alt,
            shift: false,
        };
    }

    // Не-ASCII: ищем латинский символ той же физической клавиши.
    let lower = typed.to_lowercase().next().unwrap_or(typed);
    let latin = RU_POSITIONS
        .iter()
        .find(|(ru, _)| *ru == lower)
        .map(|(_, latin)| *latin);
    match latin {
        Some(latin) => {
            let key = match latin {
                '[' => Key::Char('['),
                ']' => Key::Char(']'),
                ';' => Key::Char(';'),
                '\'' => Key::Char('\''),
                ',' => Key::Char(','),
                '.' => Key::Char('.'),
                '`' => Key::Char('`'),
                other => Key::Char(other.to_ascii_uppercase()),
            };
            Chord {
                key,
                ctrl,
                alt,
                shift,
            }
        }
        // Символ, которого нет ни в одной известной раскладке: совпадения нет.
        None => Chord {
            key: Key::Char('\u{0}'),
            ctrl,
            alt,
            shift,
        },
    }
}

/// Итог переназначения: что привязали и у кого отобрали клавишу.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rebind {
    pub command: Command,
    pub chord: Chord,
    pub displaced: Option<Command>,
}

/// Привязки: одна карта на всё приложение, ключ — `Chord`.
#[derive(Clone, Debug, Default)]
pub struct KeyMap {
    map: HashMap<Chord, Command>,
    /// Порядок привязок: первая у команды — primary, её и показывают меню и подсказки.
    bindings: Vec<(Chord, Command)>,
}

impl KeyMap {
    pub fn from_bindings(bindings: &[(Chord, Command)]) -> Self {
        let mut map = HashMap::new();
        for (chord, command) in bindings {
            map.insert(*chord, *command);
        }
        Self {
            map,
            bindings: bindings.to_vec(),
        }
    }

    /// Основная клавиша команды — первая в списке привязок (правило `KEYS.md` §1.2).
    pub fn primary_chord(&self, command: Command) -> Option<Chord> {
        self.bindings
            .iter()
            .find(|(_, bound)| *bound == command)
            .map(|(chord, _)| *chord)
    }

    pub fn primary_label(&self, command: Command) -> Option<String> {
        self.primary_chord(command).map(Chord::label)
    }

    pub fn bindings(&self) -> &[(Chord, Command)] {
        &self.bindings
    }

    pub fn default_map() -> Self {
        Self::from_bindings(&default_bindings())
    }

    pub fn command_for(&self, chord: &Chord) -> Option<Command> {
        self.map.get(chord).copied()
    }

    pub fn command_for_typed(&self, typed: char, ctrl: bool, alt: bool, shift: bool) -> Option<Command> {
        self.command_for(&resolve_typed(typed, ctrl, alt, shift))
    }

    /// Все клавиши команды — в порядке привязки, первая остаётся primary.
    pub fn chords_for(&self, command: Command) -> Vec<Chord> {
        self.bindings
            .iter()
            .filter(|(_, bound)| *bound == command)
            .map(|(chord, _)| *chord)
            .collect()
    }

    /// Привязать клавишу к команде (`KEYS.md` §8, экран настроек клавиш).
    /// Прежние привязки команды снимаются целиком, новая встаёт на место первой: primary не
    /// размножается. Клавиша, занятая другой командой, у той отбирается — иначе на одном нажатии
    /// висели бы две команды и решал бы порядок в `HashMap`. Отобранная команда названа в итоге.
    pub fn rebind(&mut self, command: Command, chord: Chord) -> Rebind {
        let slot = self
            .bindings
            .iter()
            .position(|(_, bound)| *bound == command);
        let displaced = self
            .map
            .get(&chord)
            .copied()
            .filter(|owner| *owner != command);
        self.bindings
            .retain(|(bound, owner)| *owner != command && *bound != chord);
        self.map
            .retain(|bound, owner| *owner != command && *bound != chord);
        let entry = (chord, command);
        match slot {
            Some(index) if index <= self.bindings.len() => self.bindings.insert(index, entry),
            _ => self.bindings.push(entry),
        }
        self.map.insert(chord, command);
        Rebind {
            command,
            chord,
            displaced,
        }
    }

    /// Вернуть команде дефолтные привязки: пользовательские снимаются, а дефолтная клавиша, ушедшая
    /// другой команде, забирается назад. Ставятся **все** дефолтные клавиши разом, в порядке таблицы
    /// (первая — primary): поштучно `rebind` снимал бы предыдущие, и от пары `enter` + `ctrl-pagedown`
    /// остался бы только последний.
    pub fn reset(&mut self, command: Command) -> Vec<Rebind> {
        let defaults: Vec<Chord> = default_bindings()
            .into_iter()
            .filter(|(_, bound)| *bound == command)
            .map(|(chord, _)| chord)
            .collect();
        // Кого сдвигаем — считаем до правки карты, иначе владельцы пропадут.
        let displaced: Vec<Option<Command>> = defaults
            .iter()
            .map(|chord| {
                self.map
                    .get(chord)
                    .copied()
                    .filter(|owner| *owner != command)
            })
            .collect();
        self.bindings
            .retain(|(bound, owner)| *owner != command && !defaults.contains(bound));
        self.map
            .retain(|bound, owner| *owner != command && !defaults.contains(bound));
        defaults
            .into_iter()
            .zip(displaced)
            .map(|(chord, displaced)| {
                self.bindings.push((chord, command));
                self.map.insert(chord, command);
                Rebind {
                    command,
                    chord,
                    displaced,
                }
            })
            .collect()
    }

    /// Совпадают ли привязки команды с дефолтными (порядок тоже важен: он задаёт primary).
    pub fn is_default(&self, command: Command) -> bool {
        let defaults: Vec<Chord> = default_bindings()
            .into_iter()
            .filter(|(_, bound)| *bound == command)
            .map(|(chord, _)| chord)
            .collect();
        self.chords_for(command) == defaults
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

/// Дефолтные привязки — зеркало `docs/KEYS.md`. Порядок внутри команды задаёт
/// primary-клавишу: первая и есть та, что показывают меню и подсказки.
pub fn default_bindings() -> Vec<(Chord, Command)> {
    /// Разбор строки привязки из таблицы: таблица своя и статичная, поэтому
    /// опечатка — это ошибка программиста, а не данные пользователя. Ловит её
    /// тест `every_default_binding_parses`, а не тихая подмена команды.
    #[allow(clippy::expect_used)]
    fn chord(text: &str) -> Chord {
        Chord::parse(text).expect("дефолтная привязка обязана разбираться")
    }
    let mut out = Vec::new();
    let mut bind = |text: &str, command: Command| out.push((chord(text), command));

    bind("up", Command::CursorUp);
    bind("down", Command::CursorDown);
    bind("left", Command::CursorLeft);
    bind("right", Command::CursorRight);
    bind("home", Command::CursorFirst);
    bind("end", Command::CursorLast);
    bind("pageup", Command::PageUp);
    bind("pagedown", Command::PageDown);

    bind("enter", Command::Activate);
    bind("ctrl-pagedown", Command::Activate);
    bind("backspace", Command::Leave);
    bind("ctrl-pageup", Command::Leave);
    bind("tab", Command::SwitchPane);
    bind("ctrl-u", Command::SwapPanes);
    bind("ctrl-shift-u", Command::SwapPanesAll);
    // Выбор диска — та же пара клавиш, что в TC: `Alt+F1` слева, `Alt+F2` справа.
    bind("alt-f1", Command::DrivesLeft);
    bind("alt-f2", Command::DrivesRight);
    bind("alt-down", Command::HistoryList);
    bind("alt-shift-down", Command::HistoryListAll);
    bind("ctrl-d", Command::Favorites);
    bind("ctrl-shift-t", Command::NewTabBackground);
    bind("ctrl-shift-b", Command::BranchSelected);
    bind("ctrl-f10", Command::FilterAll);
    bind("ctrl-f11", Command::FilterPrograms);
    bind("ctrl-f12", Command::FilterDialog);
    bind("alt-shift-enter", Command::DirSizesAll);
    bind("shift-f2", Command::CompareDirs);
    bind("ctrl-p", Command::CommandLinePath);
    bind("ctrl-e", Command::CommandLinePrev);
    // `Ctrl+Enter` — выполнить набранное: строка ввода без клавиши запуска была бы
    // мёртвой в окне, где мышью в неё не попасть.
    bind("ctrl-enter", Command::CommandLineRun);
    bind("ctrl-shift-e", Command::CommandLineClear);
    bind("ctrl-left", Command::OpenInLeft);
    bind("ctrl-right", Command::OpenInRight);
    bind("ctrl-i", Command::GoToOtherPane);
    bind("ctrl-\\", Command::GoToRoot);
    bind("alt-left", Command::HistoryBack);
    bind("alt-right", Command::HistoryForward);
    bind("ctrl-t", Command::NewTab);
    bind("ctrl-up", Command::OpenTabHere);
    bind("ctrl-shift-up", Command::OpenTabHereOther);
    bind("ctrl-w", Command::CloseTab);
    // Наше: в TC повторного открытия вкладки нет, а `Ctrl+Shift+T` там занят
    // «вкладкой в фоне» (`KEYS.md` §5), поэтому клавиша своя.
    bind("ctrl-alt-t", Command::ReopenTab);
    bind("ctrl-shift-w", Command::CloseAllTabs);
    bind("ctrl-tab", Command::NextTab);
    bind("ctrl-shift-tab", Command::PrevTab);

    // В Total Commander `F2` открывает переименование, а `Ctrl+R` перечитывает каталог.
    bind("ctrl-r", Command::Refresh);
    bind("ctrl-h", Command::ToggleHidden);

    bind("ctrl-f1", Command::ViewBrief);
    bind("ctrl-f2", Command::ViewDetailed);
    bind("ctrl-shift-f5", Command::Shortcut);
    bind("num/", Command::RestoreSelection);
    bind("ctrl-f3", Command::SortByName);
    bind("ctrl-1", Command::SortByName);
    bind("ctrl-f4", Command::SortByType);
    bind("ctrl-2", Command::SortByType);
    bind("ctrl-f5", Command::SortByModified);
    bind("ctrl-3", Command::SortByModified);
    bind("ctrl-f6", Command::SortBySize);
    bind("ctrl-4", Command::SortBySize);
    bind("ctrl-f7", Command::SortUnsorted);
    bind("ctrl-b", Command::BranchView);

    bind("insert", Command::ToggleMark);
    // Клавиша меню TC — `Ctrl+L`; `Space` остаётся второй, как в TC же.
    // «Просмотр эскизов» — та же клавиша, что в TC.
    bind("ctrl-shift-f1", Command::ViewThumbnails);
    // «Быстрый просмотр» — `Ctrl+Q`, как в TC.
    bind("ctrl-q", Command::QuickView);
    bind("alt-f7", Command::SearchFiles);
    // «Показать попадания панелью» — наша клавиша (в TC это кнопка в окне результатов):
    // `Ctrl+Shift+P` рядом с `Alt+F7`, чтобы не отбирать ничего у поиска.
    bind("ctrl-shift-p", Command::SearchToPanel);
    // Сохранение условий поиска: `Ctrl+S` занят фильтром, поэтому с `Shift`.
    bind("ctrl-shift-s", Command::SearchSaveQuery);
    // Список сохранённых запросов: та же `F7`, что у поиска, но с `Alt+Shift`.
    bind("alt-shift-f7", Command::SearchQueries);
    // режим шаблона у поиска файлов и у замены. Двери `search regex` и
    // `edit replace-regex` были первыми (I16), а клавиши не было — окно включало режим
    // только чужой рукой. `Ctrl+Alt` не отбирает ничего у TC-привычек.
    bind("ctrl-alt-s", Command::ToggleSearchRegex);
    bind("ctrl-alt-r", Command::ToggleReplaceRegex);
    // Снимок каталога: одна клавиша на «снять» и «сравнить» — что именно, скажет
    // подпись пункта в меню «Custom»; состояние решает оболочка, а не рендер.
    bind("ctrl-alt-d", Command::DirSnapshot);
    // Проверка копии: режим был только дверью `verify`. `Ctrl+Alt+V`
    // двигает его по кругу и пишет в то же поле, что дверь, — спорить им не о чем.
    bind("ctrl-alt-v", Command::CycleVerify);
    // четыре экрана, у которых были только двери протокола. Все четыре — наши:
    // в TC корзины нет вовсе, дубликаты ищут отдельной программой, а «остатки» и «журнал
    // аварии» — наши собственные механизмы. Потому `Ctrl+Alt`, а не TC-привычки.
    bind("ctrl-alt-l", Command::TrashList);
    bind("ctrl-alt-o", Command::LeftoverParts);
    bind("ctrl-alt-i", Command::Recovery);
    bind("ctrl-alt-f", Command::FindDuplicates);
    bind("ctrl-l", Command::DirSize);
    bind("space", Command::ToggleMarkStay);
    bind("shift-up", Command::MarkUpExtend);
    bind("shift-down", Command::MarkDownExtend);
    bind("shift-left", Command::MarkFirstExtend);
    bind("shift-home", Command::MarkFirstExtend);
    bind("shift-right", Command::MarkLastExtend);
    bind("shift-end", Command::MarkLastExtend);
    bind("ctrl-a", Command::MarkAll);
    bind("ctrl-shift-a", Command::ClearMarks);
    bind("num*", Command::InvertMarks);
    bind("alt-+", Command::MarkSameExtension);
    bind("alt--", Command::UnmarkSameExtension);
    bind("num+", Command::MarkMask);
    bind("num-", Command::UnmarkMask);

    bind("ctrl-s", Command::FocusFilter);
    bind("escape", Command::ClearFilter);

    bind("f3", Command::View);
    bind("f4", Command::Edit);
    bind("f5", Command::Copy);
    bind("f6", Command::Move);
    bind("f7", Command::CreateDir);
    bind("f8", Command::Delete);
    // `Delete` — тот же вопрос, что `F8` (в корзину): клавиша в TC удаляет, а не висит в воздухе.
    bind("delete", Command::Delete);
    // В просмотре та же дверь, что у кнопки: переключатель разметки/исходника.
    bind("ctrl-shift-m", Command::ToggleViewerRaw);
    // Текст в окнах `F3`/`F4`: поиск, замена, переход к строке и кегль. Клавиши
    // одни на окно и на протокол — окно пересылает их модели, а не решает само
    // (иначе мышь крупнее, а клавиша нет — то, из-за чего кегль расходился).
    bind("ctrl-f", Command::FindText);
    bind("ctrl-shift-f", Command::ReplaceText);
    bind("ctrl-g", Command::GotoLine);
    bind("ctrl-=", Command::ZoomIn);
    bind("ctrl-shift-=", Command::ZoomIn);
    bind("ctrl--", Command::ZoomOut);
    bind("ctrl-0", Command::ZoomReset);
    bind("alt-z", Command::ToggleWrap);
    // Дерево каталогов (TC: `Ctrl+F8`). Дерево в отдельной панели — `Ctrl+Shift+F8`,
    // пока нет: это другая раскладка, а не другая дверь.
    bind("ctrl-f8", Command::DirectoryTree);
    bind("alt-f10", Command::DirectoryTree);
    // обе клавиши — наше, в карте TC этих функций нет (`F11` не назначена вовсе).
    // Бумага просилась на `Ctrl+Shift+P`, но этот аккорд у нас уже занят `SearchToPanel`
    // (наш же поиск «в отдельную панель»), а две команды на одном аккорде — молча потерянная
    // клавиша. Поэтому `Ctrl+Shift+D` — свободен и в нашей карте, и в карте TC.
    bind("f11", Command::ToggleReadingMode);
    bind("ctrl-shift-d", Command::CycleTextPaper);
    bind("ctrl-n", Command::EditorNew);
    bind("shift-delete", Command::DeletePermanent);
    bind("ctrl-c", Command::ClipboardCopy);
    bind("ctrl-x", Command::ClipboardCut);
    bind("ctrl-v", Command::Paste);
    bind("shift-f4", Command::CreateFile);
    bind("f2", Command::Rename);
    bind("shift-f6", Command::Rename);
    bind("ctrl-m", Command::MassRename);
    bind("alt-enter", Command::Properties);
    bind("alt-f4", Command::Quit);
    bind("ctrl-k", Command::CommandPalette);
    bind("ctrl-shift-k", Command::KeySettings);
    bind("f9", Command::MenuOpen);
    // Alt-мнемоники меню-бара (как в Total Commander): буква — латинская, потому
    // что привязка живёт в карте, а карта не зависит от раскладки клавиатуры.
    bind("alt-f", Command::MenuFiles);
    bind("alt-s", Command::MenuMark);
    bind("alt-n", Command::MenuGo);
    bind("alt-v", Command::MenuShow);
    bind("alt-t", Command::MenuTabs);
    bind("alt-c", Command::MenuConfig);
    bind("alt-i", Command::MenuTools);
    bind("alt-u", Command::MenuOwn);
    bind("alt-h", Command::MenuHelp);
    bind("shift-f10", Command::ContextMenu);
    bind("f10", Command::MenuClose);

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_label_round_trip() {
        for text in ["ctrl-shift-f1", "f5", "ctrl-+", "num*", "alt-enter", "insert", "ctrl--"] {
            let chord = Chord::parse(text).expect(text);
            let label = chord.label();
            assert!(!label.is_empty(), "{text} → пустая подпись");
        }
        assert_eq!(Chord::parse("ctrl-shift-f1").unwrap().label(), "Ctrl+Shift+F1");
        assert_eq!(Chord::parse("ctrl-+").unwrap().label(), "Ctrl+Num +");
        assert_eq!(Chord::parse("ctrl--").unwrap().label(), "Ctrl+Num -");
        assert_eq!(Chord::parse("num*").unwrap().label(), "Num *");
    }

    #[test]
    fn russian_layout_resolves_by_physical_position() {
        // Ctrl+С на русской раскладке — это Ctrl+C.
        let chord = resolve_typed('с', true, false, false);
        assert_eq!(chord, Chord::ctrl(Key::Char('C')));
        // ю стоит на месте точки: Ctrl+Ю = Ctrl+.
        let chord = resolve_typed('ю', true, false, false);
        assert_eq!(chord.key, Key::Char('.'));
        assert!(chord.ctrl);
    }

    #[test]
    fn latin_letters_keep_their_label_not_their_position() {
        let chord = resolve_typed('z', true, false, false);
        assert_eq!(chord, Chord::ctrl(Key::Char('Z')));
    }

    #[test]
    fn digits_are_by_position_and_numpad_equals_main_keys() {
        assert_eq!(resolve_typed('4', true, false, false).key, Key::Char('4'));
        assert_eq!(resolve_typed('+', true, false, true).key, Key::Plus);
        assert!(
            !resolve_typed('+', true, false, true).shift,
            "неявный Shift у символа не входит в привязку"
        );
    }

    #[test]
    fn shift_matters_for_letters_only() {
        assert_ne!(
            resolve_typed('k', true, true, false),
            resolve_typed('k', true, false, false)
        );
        assert_eq!(
            resolve_typed('*', true, false, false),
            resolve_typed('*', true, false, true)
        );
    }

    #[test]
    fn default_bindings_do_not_share_a_chord() {
        let mut seen: HashMap<Chord, Command> = HashMap::new();
        for (chord, command) in default_bindings() {
            if let Some(previous) = seen.insert(chord, command) {
                panic!("{chord:?} назначена и {previous:?}, и {command:?}");
            }
        }
    }

    #[test]
    fn primary_label_is_the_first_binding_not_the_second_alias() {
        let map = KeyMap::default_map();
        for command in Command::ALL {
            let Some((first, _)) = map.bindings().iter().find(|(_, bound)| *bound == command) else {
                continue;
            };
            assert_eq!(
                map.primary_chord(command),
                Some(*first),
                "{command:?}: primary обязан быть первой привязкой"
            );
        }
        assert_eq!(map.primary_label(Command::SortBySize).as_deref(), Some("Ctrl+F6"));
        assert_eq!(map.primary_label(Command::Copy).as_deref(), Some("F5"));
        assert_eq!(map.primary_label(Command::ToggleMark).as_deref(), Some("Insert"));
    }

    #[test]
    fn menu_primary_is_the_first_binding() {
        let bindings = default_bindings();
        let first = bindings
            .iter()
            .find(|(_, command)| *command == Command::SortBySize)
            .map(|(chord, _)| chord.label())
            .expect("у сортировки по размеру есть привязка");
        assert_eq!(first, "Ctrl+F6", "primary должен быть клавишей TC");
    }

    #[test]
    fn keymap_finds_command_for_russian_typed_key() {
        // «к» стоит на позиции R: с русской раскладкой Ctrl+К — это Ctrl+R (Refresh).
        let map = KeyMap::default_map();
        assert_eq!(
            map.command_for_typed('к', true, false, false),
            Some(Command::Refresh)
        );
        // «р» стоит на позиции H: Ctrl+Р — скрытие файлов.
        assert_eq!(
            map.command_for_typed('р', true, false, false),
            Some(Command::ToggleHidden)
        );
        // Ctrl+С (позиция C) — буфер обмена, а не файловое копирование (это F5).
        assert_eq!(
            map.command_for_typed('с', true, false, false),
            Some(Command::ClipboardCopy)
        );
    }

    #[test]
    fn rebind_moves_the_primary_and_takes_the_chord_from_its_old_owner() {
        let mut map = KeyMap::default_map();
        let f4 = Chord::parse("f4").unwrap();

        // F4 занята правкой; отдаём её просмотру.
        let outcome = map.rebind(Command::View, f4);
        assert_eq!(outcome.command, Command::View);
        assert_eq!(outcome.chord, f4);
        assert_eq!(
            outcome.displaced,
            Some(Command::Edit),
            "F3 была у правки, и это нужно назвать"
        );
        assert_eq!(map.command_for(&f4), Some(Command::View));
        assert_eq!(map.primary_label(Command::View).as_deref(), Some("F4"));
        assert_eq!(
            map.chords_for(Command::Edit),
            Vec::new(),
            "у отобранной команды не осталось чужих привязок"
        );
    }

    #[test]
    fn delete_key_is_bound_to_the_same_command_as_f8() {
        let map = KeyMap::default_map();
        assert_eq!(
            map.command_for(&Chord::parse("delete").unwrap()),
            Some(Command::Delete),
            "plain Delete в панелях — тот же вопрос, что F8"
        );
        assert_eq!(
            map.primary_label(Command::Delete).as_deref(),
            Some("F8"),
            "главной подписью остаётся F8"
        );
    }

    #[test]
    fn rebind_replaces_the_whole_command_instead_of_stacking_bindings() {
        let mut map = KeyMap::default_map();
        let before = map.chords_for(Command::Copy);
        assert!(!before.is_empty());
        map.rebind(Command::Copy, Chord::parse("ctrl-shift-c").unwrap());
        assert_eq!(
            map.chords_for(Command::Copy),
            vec![Chord::parse("ctrl-shift-c").unwrap()],
            "одна клавиша на команду после переназначения"
        );
        let f5 = Chord::parse("f5").unwrap();
        assert_eq!(map.command_for(&f5), None, "старая клавиша освободилась");
    }

    #[test]
    fn reset_returns_the_default_bindings_and_steals_back_the_taken_key() {
        let mut map = KeyMap::default_map();
        let f5 = Chord::parse("f5").unwrap();
        map.rebind(Command::View, f5);
        assert_eq!(map.command_for(&f5), Some(Command::View));
        assert!(!map.is_default(Command::Copy));

        map.reset(Command::Copy);
        assert_eq!(map.command_for(&f5), Some(Command::Copy));
        assert_eq!(
            map.command_for(&Chord::parse("f4").unwrap()),
            Some(Command::Edit)
        );
        assert!(map.is_default(Command::Copy));
        assert!(!map.is_default(Command::View));
    }

    #[test]
    fn reset_brings_back_every_default_chord_not_only_the_last() {
        // У `Activate` две дефолтные клавиши: `Enter` и `Ctrl+PgDn`. Поштучный сброс снимал привязки
        // команды на каждой итерации и оставлял только последнюю — `Enter` переставал открывать каталог,
        // а испорченный набор ещё и уезжал в файл настроек.
        let mut map = KeyMap::default_map();
        let f7 = Chord::parse("f7").unwrap();
        map.rebind(Command::Activate, f7);
        assert!(!map.is_default(Command::Activate));

        map.reset(Command::Activate);
        assert_eq!(
            map.chords_for(Command::Activate),
            vec![
                Chord::parse("enter").unwrap(),
                Chord::parse("ctrl-pagedown").unwrap()
            ],
            "обе дефолтные клавиши на месте, порядок — как в таблице"
        );
        assert!(map.is_default(Command::Activate), "команда снова дефолтная");
        assert_eq!(
            map.command_for(&Chord::parse("enter").unwrap()),
            Some(Command::Activate)
        );
        assert_eq!(map.command_for(&f7), None, "занятая f7 освободилась");
    }

    #[test]
    fn reset_takes_back_a_default_key_that_was_given_away() {
        // `F2` отобрали у переименования: сброс возвращает и её, и `Shift+F6`.
        let mut map = KeyMap::default_map();
        let f2 = Chord::parse("f2").unwrap();
        map.rebind(Command::View, f2);
        assert_eq!(map.command_for(&f2), Some(Command::View));

        map.reset(Command::Rename);
        assert_eq!(
            map.chords_for(Command::Rename),
            vec![
                Chord::parse("f2").unwrap(),
                Chord::parse("shift-f6").unwrap()
            ]
        );
        assert_eq!(map.command_for(&f2), Some(Command::Rename));
        assert!(!map.is_default(Command::View), "у `View` клавиша отобрана");
    }
}
