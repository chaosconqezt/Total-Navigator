//! Меню, палитра, настройка клавиш, массовое переименование — методы `Shell` по темам:
//! правила видимости и поля те же, что в `lib.rs`, меняется только адрес.

use super::*;

impl Shell {
    pub fn keys_screen(&self) -> Option<&KeySettings> {
        self.keys.as_ref()
    }

    /// Строки экрана: команда, основная клавиша, признак дефолта.
    pub fn keys_rows(&self) -> Vec<KeyRow> {
        self.keys
            .as_ref()
            .map(|screen| screen.rows(&self.map))
            .unwrap_or_default()
    }

    pub fn keys_open(&mut self) -> Outcome {
        self.dialog = None;
        self.menu = None;
        self.palette = None;
        self.keys = Some(KeySettings::default());
        Outcome::Done
    }

    pub fn keys_close(&mut self) -> Outcome {
        self.keys = None;
        Outcome::Done
    }

    pub fn keys_move(&mut self, delta: isize) -> Outcome {
        let count = self.keys_rows().len();
        if let Some(screen) = self.keys.as_mut() {
            screen.move_selection(delta, count);
        }
        Outcome::Done
    }

    pub fn keys_capture(&mut self) -> Outcome {
        if let Some(screen) = self.keys.as_mut() {
            screen.capturing = true;
            screen.message = None;
            Outcome::Done
        } else {
            Outcome::Error("keys-closed".to_string())
        }
    }

    pub fn keys_cancel_capture(&mut self) -> Outcome {
        if let Some(screen) = self.keys.as_mut() {
            screen.capturing = false;
            screen.message = None;
        }
        Outcome::Done
    }

    /// Прочитать привязки из файла настроек. Испорченные строки не глотаются: они
    /// превращаются в сообщение, которое видно в экране клавиш и в `state`.
    pub(crate) fn load_keys(&mut self) {
        match tn_fs::config::read(&self.keys_path) {
            Ok(None) => {}
            Ok(Some(text)) => {
                let (map, problems) = tn_core::key_config::parse(&text);
                self.map = map;
                if !problems.is_empty() {
                    self.keys_note = Some(format!("настройки: {}", problems.join("; ")));
                }
            }
            Err(error) => {
                self.keys_note = Some(format!("настройки не прочитаны: {}", error.code()));
            }
        }
    }

    /// Записать привязки: только отличия от умолчаний, с сохранением резерва.
    pub(crate) fn save_keys(&mut self) {
        let text = tn_core::key_config::to_text(&self.map);
        match tn_fs::config::write(&self.keys_path, &text) {
            Ok(warnings) => self.keys_note = (!warnings.is_empty()).then(|| warnings.join("; ")),
            Err(error) => {
                self.keys_note = Some(format!("настройки не сохранены: {}", error.wire()));
            }
        }
    }

    /// Где лежат привязки клавиш: путь виден агенту в `state`.
    pub fn keys_path(&self) -> &Path {
        &self.keys_path
    }

    pub fn keys_note(&self) -> Option<&str> {
        self.keys_note.as_deref()
    }

    pub fn keys_bind(&mut self, text: &str) -> Outcome {
        if self.keys.is_none() {
            return Outcome::Error("keys-closed".to_string());
        }
        let Some(command) = self
            .keys
            .as_ref()
            .and_then(|screen| screen.selected_row(&self.map))
            .map(|row| row.command)
        else {
            return Outcome::Error("keys-empty".to_string());
        };
        let Some(chord) = Chord::parse(text) else {
            if let Some(screen) = self.keys.as_mut() {
                screen.message = Some(format!("клавиша не разобрана: {text}"));
            }
            return Outcome::Error(format!("unknown-key: {text}"));
        };
        let outcome = self.map.rebind(command, chord);
        let message = match outcome.displaced {
            Some(other) => format!(
                "{} → {} (отобрана у «{}»)",
                menu::title(command),
                chord.label(),
                menu::title(other)
            ),
            None => format!("{} → {}", menu::title(command), chord.label()),
        };
        if let Some(screen) = self.keys.as_mut() {
            screen.capturing = false;
            screen.message = Some(message);
        }
        self.save_keys();
        Outcome::Done
    }

    /// `Delete` в экране: вернуть команде дефолтные привязки.
    pub fn keys_reset(&mut self) -> Outcome {
        let Some(command) = self
            .keys
            .as_ref()
            .and_then(|screen| screen.selected_row(&self.map))
            .map(|row| row.command)
        else {
            return Outcome::Error("keys-empty".to_string());
        };
        self.map.reset(command);
        if let Some(screen) = self.keys.as_mut() {
            screen.message = Some(format!("{} — привязки по умолчанию", menu::title(command)));
        }
        self.save_keys();
        Outcome::Done
    }

    pub fn keys_set_filter(&mut self, text: &str) -> Outcome {
        if let Some(screen) = self.keys.as_mut() {
            screen.query.push_str(&text.to_lowercase());
            screen.selected = 0;
        }
        Outcome::Done
    }

    pub fn keys_backspace(&mut self) -> Outcome {
        if let Some(screen) = self.keys.as_mut() {
            screen.query.pop();
            screen.selected = 0;
        }
        Outcome::Done
    }

    pub fn menu(&self) -> Option<MenuState> {
        self.menu
    }

    pub fn palette(&self) -> Option<&PaletteState> {
        self.palette.as_ref()
    }

    pub fn menu_open(&mut self) -> Outcome {
        self.palette = None;
        self.menu = Some(MenuState {
            section: 0,
            item: 0,
            context: false,
        });
        Outcome::Done
    }

    /// Открыть меню на разделе **по имени** (`files`, `mark`, …) — для Alt-мнемоник. Имя, а не
    /// номер: разделы переставлялись, а клавиши должны открывать то, что человек ждёт.
    pub fn menu_open_section(&mut self, id: &str) -> Outcome {
        match menu::SECTIONS.iter().position(|section| section.id == id) {
            Some(index) => self.menu_open_at(index),
            None => Outcome::Error(format!("no-section: {id}")),
        }
    }

    /// Открыть меню на конкретном разделе: так делает клик по меню-бару.
    pub fn menu_open_at(&mut self, section: usize) -> Outcome {
        self.palette = None;
        self.keys = None;
        let last = menu::SECTIONS.len().saturating_sub(1);
        self.menu = Some(MenuState {
            section: section.min(last),
            item: 0,
            context: false,
        });
        Outcome::Done
    }

    /// `Shift+F10`: меню на элементе под курсором. Разделы — только те, что
    /// имеют смысл для файла (`menu::CONTEXT_SECTIONS`), курсор панели при
    /// этом не сдвигается: меню открывается там, где человек стоит.
    pub fn menu_open_context(&mut self) -> Outcome {
        self.palette = None;
        let mut indices = menu::context_indices();
        indices.retain(|index| *index < menu::SECTIONS.len());
        let first = indices.first().copied().unwrap_or(0);
        self.menu = Some(MenuState {
            section: first,
            item: 0,
            context: true,
        });
        Outcome::Done
    }

    pub fn menu_close(&mut self) -> Outcome {
        self.menu = None;
        Outcome::Done
    }

    pub fn menu_section(&mut self, delta: isize) -> Outcome {
        let Some(state) = self.menu.as_mut() else {
            return Outcome::Done;
        };
        let nav = if state.context {
            menu::context_indices()
        } else {
            (0..menu::SECTIONS.len()).collect()
        };
        if nav.is_empty() {
            return Outcome::Done;
        }
        let position = nav
            .iter()
            .position(|index| *index == state.section)
            .unwrap_or(0) as isize;
        let next = wrap(position + delta, nav.len() as isize) as usize;
        state.section = nav[next];
        state.item = 0;
        Outcome::Done
    }

    /// Поставить выбор на пункт по номеру — так мышь ведёт подсветку в меню. Номер вне списка
    /// (или строка без пункта) выбора не трогает: мышь на разделителе ничего не сбрасывает.
    pub fn menu_select(&mut self, item: usize) -> Outcome {
        let Some(state) = self.menu.as_mut() else {
            return Outcome::Error("menu-closed".to_string());
        };
        if item >= menu_items(state.section).len() {
            return Outcome::Done;
        }
        state.item = item;
        Outcome::Done
    }

    pub fn menu_move(&mut self, delta: isize) -> Outcome {
        if let Some(state) = self.menu.as_mut() {
            let count = menu_items(state.section).len() as isize;
            if count > 0 {
                state.item = wrap(state.item as isize + delta, count);
            }
        }
        Outcome::Done
    }

    /// Выполнить подсвеченный пункт. Меню закрывается — как в TC.
    pub fn menu_run(&mut self) -> Outcome {
        if self.menu.is_none() {
            return Outcome::Error("menu-closed".to_string());
        }
        let Some(command) = self.menu_selected_command() else {
            return Outcome::Error("menu-empty".to_string());
        };
        match command {
            MenuItem::Command(command) => {
                self.menu = None;
                self.dispatch(command)
            }
        }
    }

    /// Вариант [`menu_run`] из главного окна: не перехватывает фоновые окна `F3`/`F4`
    /// и удерживает возможный диалог за главным окном.
    pub fn menu_run_main(&mut self) -> Outcome {
        if self.menu.is_none() {
            return Outcome::Error("menu-closed".to_string());
        }
        let Some(command) = self.menu_selected_command() else {
            return Outcome::Error("menu-empty".to_string());
        };
        match command {
            MenuItem::Command(command) => {
                self.menu = None;
                self.dispatch_main(command)
            }
        }
    }

    /// Имя элемента, на котором открыто контекстное меню: агенту нужно знать, к чему относится
    /// меню, не сверяясь с отдельным `state.panes`. Строка `..` целью не считается — там меню
    /// открывается «на каталоге». Возвращает имя, а не готовый кусок JSON: экранирование — дело
    /// того, кто собирает `state` (раньше функция отдавала `null` или `"имя"` без кавычек).
    pub fn menu_target(&self) -> Option<String> {
        if !self.menu.map(|state| state.context).unwrap_or(false) {
            return None;
        }
        match self.pane(self.active).cursor_entry() {
            Some(entry) if entry.kind() != EntryKind::Parent => {
                Some(entry.name().to_string_lossy().to_string())
            }
            _ => None,
        }
    }

    pub fn menu_lines(&self) -> Vec<String> {
        let section = self.menu.map(|state| state.section).unwrap_or(0);
        menu::render(&self.map, section)
    }

    /// Меню для окна: строки с пометкой выбора и заголовком раздела, который
    /// выпадающему списку не нужен. Текст тот же, что у `menu_lines`.
    pub fn menu_view(&self) -> Vec<menu::MenuLine> {
        let (section, item) = self
            .menu
            .map(|state| (state.section, state.item))
            .unwrap_or((0, usize::MAX));
        menu::render_view(&self.map, section, item)
    }

    /// Что выполнит `Enter` в меню прямо сейчас. Одна точка правды и для выбора,
    /// и для `menu_run`: иначе подсветка и действие расходятся (баг со скриншота).
    pub fn menu_selected_command(&self) -> Option<MenuItem> {
        let state = self.menu?;
        menu_items(state.section).get(state.item).copied()
    }

    /// Сводка панели для нижней полосы: `свободно 0 Б · 0 Кб из 243 Кб, файлов: 0 из 5…`.
    /// Свободное место тома — первым в строке, а не хвостом: полоса не переносится и при узком
    /// столбце обрезает **конец**, поэтому цифра места должна стоять там, где её видно. Перед
    /// массовым копированием это первый вопрос, и он не должен требовать отдельного окна.
    pub fn pane_summary(&self, side: Side) -> String {
        let summary = self.pane(side).summary();
        match self.free_space(side) {
            Some(bytes) => format!("свободно {} · {summary}", free_text(bytes)),
            // Ответа нет — молчим, а не пишем `0 Б`: ноль читается как «места нет».
            None => summary,
        }
    }

    /// Свободное место тома панели в байтах. `None` — «не знаю» (в `state` это
    /// `null`): нет прав, нет утилиты, том не определён.
    pub fn free_space(&self, side: Side) -> Option<u64> {
        let path = self.pane(side).location();
        let (root, _) = self.free_paths.get(path)?;
        self.free_cache.get(root).and_then(|(_, bytes)| *bytes)
    }

    /// Забрать готовые ответы о свободном месте и спросить про те тома, ответ о которых устарел.
    /// Ничего не ждёт: работа идёт в своём потоке (I24). Спрашивают по пути панели, а кэшируют по
    /// корню тома — две панели на одном томе задают один вопрос. Пока ответа нет, повторный вопрос
    /// откладывается на `FREE_EVERY`, иначе кадр завалил бы поток запросами.
    pub(crate) fn poll_free_space(&mut self) {
        if let Some(probe) = self.free_probe.as_ref() {
            while let Ok((path, root, bytes)) = probe.answers.try_recv() {
                let now = Instant::now();
                self.free_cache.insert(root.clone(), (now, bytes));
                self.free_paths.insert(path, (root, now));
            }
        }
        let now = Instant::now();
        let paths = [
            self.pane(Side::Left).location().to_path_buf(),
            self.pane(Side::Right).location().to_path_buf(),
        ];
        for path in &paths {
            if let Some(root) = self.free_paths.get(path).map(|(root, _)| root.clone()) {
                let fresh = self
                    .free_cache
                    .get(&root)
                    .is_some_and(|(at, _)| now.duration_since(*at) < FREE_EVERY);
                if fresh {
                    continue;
                }
            }
            if self
                .free_paths
                .get(path)
                .is_some_and(|(_, at)| now.duration_since(*at) < FREE_EVERY)
            {
                continue;
            }
            // Поток заводится при первом вопросе: оболочке без единого кадра он
            // не нужен, а тестов у неё много.
            if self.free_probe.is_none() {
                self.free_probe = Some(FreeSpaceProbe::start());
            }
            let asked = self
                .free_probe
                .as_ref()
                .is_some_and(|probe| probe.ask.send(path.clone()).is_ok());
            if asked {
                // Корень узнаем из ответа: пока его нет, помним только вопрос.
                self.free_paths
                    .entry(path.clone())
                    .and_modify(|(_, at)| *at = now)
                    .or_insert_with(|| (PathBuf::new(), now));
            }
        }
        // Помним только пути панелей: карта не должна расти вместе с прогулкой
        // по диску, а корни томов живут в `free_cache` и не пропадают.
        self.free_paths.retain(|known, _| paths.contains(known));
    }

    /// Включена ли ветка на панели (`Ctrl+B`).
    pub fn branch(&self, side: Side) -> bool {
        self.branch[side.index()]
    }

    pub fn bottom_bar(&self) -> Vec<String> {
        menu::bottom_bar(&self.map)
    }

    /// Подпись клавиши команды по эффективной карте (`KEYS.md` §1).
    /// Вьюха не пишет `Ctrl+Shift+M` строкой: переназначение обязано дойти до окна.
    pub fn shortcut_label(&self, command: Command) -> Option<String> {
        self.map.primary_label(command)
    }

    /// Подпись контекстной клавиши окна текста (`FM-59`).
    ///
    /// Часть клавиш `F3`/`F4` живёт не в общей карте, а в обработчике окна:
    /// `Ctrl+E` в карте — `command_line_prev`, а в правке — следующая кодировка;
    /// `F5` в карте — копия, а в окне — перечитывание. Поэтому подпись собирается
    /// так: сначала та же карта, что у панелей (если команда совпала), иначе —
    /// метка нажатия, которое окно действительно обрабатывает. Одна функция на
    /// оба окна, чтобы вьюха не писала клавиши строками и не расходилась с моделью.
    pub fn text_window_key(&self, command: Command, chord: &str) -> Option<String> {
        // Порядок обратный, чем у панели: в окне текста клавишу задаёт окно, а карта
        // панелей подсказывает только тогда, когда у окна своей привязки нет. Иначе
        // `F5` подписывался бы как `Ctrl+R` (`Refresh` в карте), а в окне правки
        // `Ctrl+R` переключает «только чтение» — подсказка врала бы (`FM-59`, п. 5).
        tn_core::keys::Chord::parse(chord)
            .map(|chord| chord.label())
            .or_else(|| self.map.primary_label(command))
    }

    /// Машинная запись основной привязки — для пунктов оконных меню, которые показывают
    /// клавишу и выполняют ту же команду при переназначении.
    pub fn shortcut_chord(&self, command: Command) -> Option<String> {
        self.map.primary_chord(command).map(|chord| chord.id())
    }

    /// Проверить эффективную привязку команды по нормализованному сочетанию.
    pub fn shortcut_matches(&self, command: Command, text: &str) -> bool {
        tn_core::keys::Chord::parse(text).and_then(|chord| self.map.command_for(&chord))
            == Some(command)
    }

    pub fn palette_open(&mut self) -> Outcome {
        self.menu = None;
        self.palette = Some(PaletteState::default());
        Outcome::Done
    }

    pub fn palette_type(&mut self, text: &str) -> Outcome {
        if let Some(palette) = self.palette.as_mut() {
            palette.query.push_str(&text.to_lowercase());
        }
        Outcome::Done
    }

    /// Установить запрос целиком — так его задаёт протокол и будущее поле ввода.
    pub fn palette_set(&mut self, query: &str) -> Outcome {
        self.menu = None;
        self.palette = Some(PaletteState {
            query: query.to_string(),
        });
        Outcome::Done
    }

    pub fn palette_matches(&self) -> Vec<menu::PaletteItem> {
        let query = self
            .palette
            .as_ref()
            .map(|palette| palette.query.clone())
            .unwrap_or_default();
        menu::palette(&self.map, &query)
    }

    /// Enter в палитре: выполняется первый подходящий пункт.
    pub fn palette_run(&mut self) -> Outcome {
        let first = self.palette_matches().first().map(|item| item.command);
        match first {
            Some(command) => {
                self.palette = None;
                self.dispatch(command)
            }
            None => Outcome::Error("palette-empty".to_string()),
        }
    }

    // ---- Просмотр (F3) и правка (F4) -----------------------------------

    /// `Ctrl+M`: форма массового переименования.
    /// Правило, превью и коллизии считает `tn_fs::massrename`; диалог только показывает посчитанное
    /// и пересчитывает превью на каждый набор — в диск из отрисовки не ходим. В форму попадают
    /// отмеченные элементы, а если не отмечено ничего — строка под курсором (`..` — нет).
    pub fn open_mass_rename(&mut self) -> Outcome {
        let side = self.active;
        let pane = self.pane(side);
        let mut entries: Vec<tn_core::entry::FileEntry> = pane
            .marked()
            .into_iter()
            .filter(|entry| entry.kind() != EntryKind::Parent)
            .cloned()
            .collect();
        if entries.is_empty() {
            match pane.cursor_entry() {
                Some(entry) if entry.kind() != EntryKind::Parent => entries.push(entry.clone()),
                _ => return Outcome::Error("empty-pane".to_string()),
            }
        }
        // Имя отдаётся правилу как есть, байтами (`RenameSource::new`): на Unix имя бывает вне
        // UTF-8, и строка показа, из которой пересобрано имя, заменила бы байт на `EF BF BD`
        // (`FM-75`). Правило, которое без текста не выразить, даёт строку `Invalid` в превью и не
        // выполняется вовсе — отказ виден до `Enter`, а не после.
        let sources: Vec<tn_fs::massrename::RenameSource> = entries
            .iter()
            .map(|entry| {
                tn_fs::massrename::RenameSource::new(
                    entry.path().to_path_buf(),
                    entry.name().to_os_string(),
                    entry.kind() == EntryKind::Dir,
                )
            })
            .collect();
        // Какие имена уже есть в каталоге — вопрос не к проекции, а к модели: скрытое и
        // отфильтрованное `rows` не показывает, а `plan` обещает видеть весь каталог. Иначе
        // `notes.txt → .hidden` выглядело бы свободным и легло бы поверх чужого имени.
        // Имена соседей передаются как есть. `plan` не выводит чувствительность из ОС: пока
        // правило каталога неизвестно, preview предупреждает о возможной коллизии по регистру;
        // применение защищено переименованием без замены (`FM-105`).
        let existing: std::collections::HashSet<String> = pane.all_names().into_iter().collect();
        let mut snapshots = Vec::with_capacity(sources.len());
        for source in &sources {
            match ops::snapshot(&source.path) {
                Ok(shot) => snapshots.push(shot),
                Err(error) => return Outcome::Error(error.wire()),
            }
        }
        let count = sources.len();
        self.mass_rename = Some(MassRenameInput {
            sources,
            snapshots,
            existing,
        });
        let outcome = self.dialog_open(Dialog::mass_rename(count));
        self.refresh_mass_rename();
        outcome
    }

    /// Пересчитать превью формы по её полям. Зовётся на каждый набор, `Tab` и открытие: между
    /// «набрал» и «увидел» нет ничего, что могло бы разойтись. Без полей и без материала формы
    /// ничего не делается — форма могла быть уже закрыта.
    pub(crate) fn refresh_mass_rename(&mut self) {
        let Some(input) = self.mass_rename.clone() else {
            return;
        };
        let Some(dialog) = self.dialog.as_mut() else {
            return;
        };
        if !matches!(dialog.kind, DialogKind::MassRename) {
            return;
        }
        let fields = dialog.fields();
        let rule = rule_of(&fields);
        let plan = tn_fs::massrename::plan(&input.sources, &input.existing, &rule);
        dialog.set_prompt(mass_rename_text(&plan));
    }

    /// Выполнить план массового переименования: пары уже проверены моделью. Каждая идёт через
    /// `ops::rename_in_place`, то есть с проверкой имени и в журнал отмены. План с коллизией не
    /// выполняется вовсе: половина переименованных имён хуже, чем ни одного.
    pub(crate) fn apply_mass_rename(&mut self, fields: &[String]) -> Outcome {
        let Some(input) = self.mass_rename.take() else {
            return Outcome::Error("dialog-closed".to_string());
        };
        let rule = rule_of(fields);
        let plan = tn_fs::massrename::plan(&input.sources, &input.existing, &rule);
        if plan.is_blocked() {
            return Outcome::Error("rename-blocked".to_string());
        }
        let mut report = OpReport::default();
        let mut failure = None;
        for (from, to) in plan.pairs() {
            let Some(name) = to.file_name().map(|name| name.to_os_string()) else {
                continue;
            };
            // План относится к снимку при показе, а не к новому объекту по прежнему имени.
            let Some(shot) = input.snapshots.iter().find(|shot| shot.path == from) else {
                failure = Some(FsError::ElementChanged { path: from });
                break;
            };
            // Имя на диск идёт байтами: у не-UTF-8 имени строка потеряла бы исходные байты.
            match ops::rename_in_place_os_checked(shot, &name) {
                Ok(path) => {
                    report.files += 1;
                    report.moved.push((from, path));
                }
                Err(error) => {
                    // Первая же ошибка останавливает очередь: дальше имена уже не те,
                    // по которым строился план. Уже переименованное остаётся в отчёте и
                    // в журнале отмены: `Ctrl+Z` вернёт имена, которые успели смениться.
                    failure = Some(error);
                    break;
                }
            }
        }
        report.error = failure;
        let outcome = report_outcome("mass-rename", &report, report.files);
        self.remember_op("mass-rename", report.clone());
        self.refresh_both();
        outcome
    }

    // ---- Раскладка, синхронизация, слежение, списки ----------------------

    /// Сделать панель активной (`Левая панель` / `Правая панель`).
    pub fn activate_side(&mut self, side: Side) {
        self.active = side;
    }
}
