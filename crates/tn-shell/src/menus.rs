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
        self.dialogs.pop();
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

    /// Выбранная тема по id кита (`light`/`dark`/`system`).
    pub fn theme_id(&self) -> &str {
        &self.theme_id
    }

    /// Варианты темы, отданные семейным китом: `(id, подпись)` в порядке меню.
    pub fn theme_options(&self) -> &[(String, String)] {
        &self.theme_options
    }

    /// Где лежит выбор темы: путь виден в `state.theme`.
    pub fn theme_path(&self) -> &Path {
        &self.theme_path
    }

    /// Принять список тем от семейного кита (`gpui-kit-theme`): приложение
    /// передаёт его при старте, меню «Тема» строится из него, а не из строк
    /// в оболочке. Сохранённый выбор, которого в списке нет (тема убрана из
    /// кита), сбрасывается на `system`, а если и его нет — на первый вариант.
    pub fn set_theme_options(&mut self, options: Vec<(String, String)>) {
        self.theme_options = options;
        if !self.theme_options.is_empty()
            && !self
                .theme_options
                .iter()
                .any(|(id, _)| id == &self.theme_id)
        {
            self.theme_id = self
                .theme_options
                .iter()
                .find(|(id, _)| id == "system")
                .map(|(id, _)| id.clone())
                .unwrap_or_else(|| self.theme_options[0].0.clone());
        }
    }

    /// Прочитать выбор темы из файла настроек. Значение — id кита одной
    /// строкой; сверка со списком — в `set_theme_options`, когда список придёт.
    pub(crate) fn load_theme(&mut self) {
        match tn_fs::config::read(&self.theme_path) {
            Ok(Some(text)) => {
                let id = text.trim();
                if !id.is_empty() {
                    self.theme_id = id.to_string();
                }
            }
            Ok(None) => {}
            Err(error) => {
                self.theme_note = Some(format!("тема не прочитана: {}", error.code()));
            }
        }
    }

    /// Записать выбор темы рядом с настройками клавиш.
    fn save_theme(&mut self) {
        match tn_fs::config::write(&self.theme_path, &format!("{}\n", self.theme_id)) {
            Ok(warnings) => {
                self.theme_note = (!warnings.is_empty()).then(|| warnings.join("; "));
            }
            Err(error) => {
                self.theme_note = Some(format!("тема не сохранена: {}", error.wire()));
            }
        }
    }

    /// Поставить тему по id кита и запомнить выбор. Список пуст (протокол без
    /// окна): любой непустой id принимается — сверит стартовое приложение,
    /// когда передаст список.
    pub fn set_theme(&mut self, id: &str) -> Outcome {
        let id = id.trim();
        if id.is_empty() {
            return Outcome::Error("theme-empty".to_string());
        }
        if !self.theme_options.is_empty()
            && !self.theme_options.iter().any(|(known, _)| known == id)
        {
            return Outcome::Error(format!("unknown-theme: {id}"));
        }
        self.theme_id = id.to_string();
        self.save_theme();
        Outcome::Done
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
            submenu: false,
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
            submenu: false,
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
            submenu: false,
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
        state.submenu = false;
        Outcome::Done
    }

    /// Поставить выбор на пункт по номеру — так мышь ведёт подсветку в меню. Номер вне списка
    /// (или строка без пункта) выбора не трогает: мышь на разделителе ничего не сбрасывает.
    pub fn menu_select(&mut self, item: usize) -> Outcome {
        let Some(state) = self.menu else {
            return Outcome::Error("menu-closed".to_string());
        };
        if item >= self.menu_items_for(state.section).len() {
            return Outcome::Done;
        }
        let parent = menu_items(state.section).len();
        if let Some(state) = self.menu.as_mut() {
            state.item = item;
            // Мышь ведёт подменю темы: наведение на родителя открывает его,
            // уход на обычный пункт выше — закрывает.
            if is_theme_section(state.section) {
                if item == parent {
                    state.submenu = true;
                } else if item < parent {
                    state.submenu = false;
                }
            }
        }
        Outcome::Done
    }

    pub fn menu_move(&mut self, delta: isize) -> Outcome {
        let Some(state) = self.menu else {
            return Outcome::Done;
        };
        let count = self.menu_items_for(state.section).len() as isize;
        if count == 0 {
            return Outcome::Done;
        }
        let next = wrap(state.item as isize + delta, count);
        if let Some(state) = self.menu.as_mut() {
            state.item = next;
            // Уход с вариантов темы на обычный пункт закрывает подменю;
            // круг внутри списка (родитель ↔ варианты) его не трогает.
            if is_theme_section(state.section) && next < menu_items(state.section).len() {
                state.submenu = false;
            }
        }
        Outcome::Done
    }

    /// Стрелка влево в меню: открытое подменю темы сначала закрывается
    /// (курсор — на родителя), и только закрытое отдаёт влево соседнему разделу.
    pub fn menu_left(&mut self) -> Outcome {
        if self.menu.is_some_and(|state| state.submenu) {
            let parent = self
                .menu
                .map(|state| menu_items(state.section).len())
                .unwrap_or(0);
            if let Some(state) = self.menu.as_mut() {
                state.item = parent;
                state.submenu = false;
            }
            return Outcome::Done;
        }
        self.menu_section(-1)
    }

    /// Стрелка вправо в меню: на родителе «Тема» раскрывает подменю и ставит
    /// выбор на первый вариант; внутри подменю вправо — остаться на месте.
    pub fn menu_right(&mut self) -> Outcome {
        if self.menu.is_some_and(|state| state.submenu) {
            return Outcome::Done;
        }
        if let Some(state) = self.menu
            && is_theme_section(state.section)
            && !self.theme_options.is_empty()
        {
            let parent = menu_items(state.section).len();
            if state.item == parent {
                if let Some(state) = self.menu.as_mut() {
                    state.submenu = true;
                    state.item = parent + 1;
                }
                return Outcome::Done;
            }
        }
        self.menu_section(1)
    }

    /// `Esc` в меню: открытое подменю закрывается первым, всё меню — следующим.
    pub fn menu_escape(&mut self) -> Outcome {
        if self.menu.is_some_and(|state| state.submenu) {
            let parent = self
                .menu
                .map(|state| menu_items(state.section).len())
                .unwrap_or(0);
            if let Some(state) = self.menu.as_mut() {
                state.item = parent;
                state.submenu = false;
            }
            return Outcome::Done;
        }
        self.menu_close()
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
            MenuItem::ThemeParent => self.menu_open_theme(),
            MenuItem::ThemeOption(id) => {
                self.menu = None;
                self.set_theme(&id)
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
            MenuItem::ThemeParent => self.menu_open_theme(),
            MenuItem::ThemeOption(id) => {
                self.menu = None;
                self.set_theme(&id)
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
        let mut lines = menu::render(&self.map, section);
        if is_theme_section(section) && !self.theme_options.is_empty() {
            lines.push("  Тема ▸".to_string());
            if self.menu.is_some_and(|state| state.submenu) {
                lines.extend(self.menu_submenu_view().into_iter().map(|line| line.text));
            }
        }
        lines
    }

    /// Меню для окна: строки с пометкой выбора и заголовком раздела, который
    /// выпадающему списку не нужен. Текст тот же, что у `menu_lines`.
    pub fn menu_view(&self) -> Vec<menu::MenuLine> {
        let (section, item) = self
            .menu
            .map(|state| (state.section, state.item))
            .unwrap_or((0, usize::MAX));
        let mut lines = menu::render_view(&self.map, section, item);
        // Родитель подменю темы: статике ядра он не принадлежит — варианты
        // отдаёт семейный кит, и оболочка добавляет их строки здесь.
        if is_theme_section(section) && !self.theme_options.is_empty() {
            let parent = menu_items(section).len();
            lines.push(menu::MenuLine {
                text: String::new(),
                title: String::new(),
                key: None,
                missing: false,
                marked: false,
                selected: false,
                header: false,
                selectable: false,
                item: None,
            });
            lines.push(menu::MenuLine {
                text: "  Тема ▸".to_string(),
                title: "Тема ▸".to_string(),
                key: None,
                missing: false,
                marked: false,
                selected: item == parent,
                header: false,
                selectable: true,
                item: Some(parent),
            });
        }
        lines
    }

    /// Строки открытого подменю «Тема»: варианты кита, текущая отмечена.
    /// Пусто, когда подменю закрыто или список кита не передан.
    pub fn menu_submenu_view(&self) -> Vec<menu::MenuLine> {
        let Some(state) = self.menu else {
            return Vec::new();
        };
        if !state.submenu || !is_theme_section(state.section) {
            return Vec::new();
        }
        let parent = menu_items(state.section).len();
        self.theme_options
            .iter()
            .enumerate()
            .map(|(index, (id, title))| {
                let marked = id == &self.theme_id;
                menu::MenuLine {
                    text: format!("{} {}", if marked { "✓" } else { " " }, title),
                    title: title.clone(),
                    key: None,
                    missing: false,
                    marked,
                    selected: state.item == parent + 1 + index,
                    header: false,
                    selectable: true,
                    item: Some(parent + 1 + index),
                }
            })
            .collect()
    }

    /// Номер пункта-родителя открытого подменю темы: окно по нему ставит
    /// вложенный список ровно у строки «Тема».
    pub fn theme_submenu_parent(&self) -> Option<usize> {
        let state = self.menu?;
        if state.submenu
            && is_theme_section(state.section)
            && !self.theme_options.is_empty()
        {
            Some(menu_items(state.section).len())
        } else {
            None
        }
    }

    /// Раскрыть подменю темы и поставить выбор на первый вариант (`Enter`
    /// на родителе). Меню при этом остаётся открытым.
    fn menu_open_theme(&mut self) -> Outcome {
        let Some(state) = self.menu else {
            return Outcome::Error("menu-closed".to_string());
        };
        let parent = menu_items(state.section).len();
        if let Some(state) = self.menu.as_mut() {
            state.submenu = true;
            state.item = parent + 1;
        }
        Outcome::Done
    }

    /// Пункты раздела с темой: статика ядра плюс родитель «Тема», а при
    /// открытом подменю — ещё и варианты кита. Единственный список для
    /// выбора, движения и запуска: номера обязаны совпадать со строками.
    fn menu_items_for(&self, section: usize) -> Vec<MenuItem> {
        let mut items = menu_items(section);
        if is_theme_section(section) && !self.theme_options.is_empty() {
            items.push(MenuItem::ThemeParent);
            if self.menu.is_some_and(|state| state.submenu) {
                items.extend(
                    self.theme_options
                        .iter()
                        .map(|(id, _)| MenuItem::ThemeOption(id.clone())),
                );
            }
        }
        items
    }

    /// Что выполнит `Enter` в меню прямо сейчас. Одна точка правды и для выбора,
    /// и для `menu_run`: иначе подсветка и действие расходятся (баг со скриншота).
    pub fn menu_selected_command(&self) -> Option<MenuItem> {
        let state = self.menu?;
        self.menu_items_for(state.section).get(state.item).cloned()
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
    /// `null`): нет прав, том не отвечает.
    pub fn free_space(&self, side: Side) -> Option<u64> {
        let path = self.pane(side).location();
        self.free_cache.get(path).and_then(|(_, bytes)| *bytes)
    }

    /// Забрать готовые ответы о свободном месте и спросить заново про те пути, чей ответ устарел.
    /// Ничего не ждёт: работа идёт в своём потоке (I24). Спрашивают и кэшируют по пути панели:
    /// сам путь уже на нужном томе, а приближённый корень из списка дисков мог указать на чужой.
    /// Пока ответа нет, повторный вопрос откладывается на `FREE_EVERY`, иначе кадр завалил бы
    /// поток запросами.
    pub(crate) fn poll_free_space(&mut self) {
        if let Some(probe) = self.free_probe.as_ref() {
            while let Ok((path, bytes)) = probe.answers.try_recv() {
                self.free_cache.insert(path, (Instant::now(), bytes));
            }
        }
        let now = Instant::now();
        let paths = [
            self.pane(Side::Left).location().to_path_buf(),
            self.pane(Side::Right).location().to_path_buf(),
        ];
        for path in &paths {
            let fresh = self
                .free_cache
                .get(path)
                .is_some_and(|(at, _)| now.duration_since(*at) < FREE_EVERY);
            if fresh {
                continue;
            }
            if self
                .free_asked
                .get(path)
                .is_some_and(|at| now.duration_since(*at) < FREE_EVERY)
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
                self.free_asked.insert(path.clone(), now);
            }
        }
        // Помним только пути панелей: обе карты не должны расти вместе с прогулкой по диску.
        self.free_asked.retain(|known, _| paths.contains(known));
        self.free_cache.retain(|known, _| paths.contains(known));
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

    /// Подпись контекстной клавиши окна текста.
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
        // `Ctrl+R` переключает «только чтение» — подсказка врала бы.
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

    // Просмотр (F3) и правка (F4)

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
        // Правило, которое без текста не выразить, даёт строку `Invalid` в превью и не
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
        // Имена соседей передаются как есть. Чувствительность регистра спрашиваем у каталога
        // по API: где API не отвечает, preview честно предупреждает о возможной
        // коллизии по регистру; применение защищено переименованием без замены.
        let existing: std::collections::HashSet<String> = pane.all_names().into_iter().collect();
        let mut snapshots = Vec::with_capacity(sources.len());
        for source in &sources {
            match ops::snapshot(&source.path) {
                Ok(shot) => snapshots.push(shot),
                Err(error) => return Outcome::Error(error.wire()),
            }
        }
        let dir = sources
            .first()
            .and_then(|source| source.path.parent())
            .map(|parent| parent.to_path_buf())
            .unwrap_or_default();
        let sensitivity = tn_fs::massrename::case_sensitivity_of(&dir);
        let count = sources.len();
        self.mass_rename = Some(MassRenameInput {
            sources,
            snapshots,
            existing,
            sensitivity,
        });
        let outcome = self.dialog_open(Dialog::mass_rename(count));
        self.refresh_mass_rename();
        outcome
    }

    /// Пересчитать превью формы по её полям. Зовётся на каждый набор, `Tab` и открытие: между
    /// «набрал» и «увидел» нет ничего, что могло бы разойтись. Без полей и без материала формы
    /// ничего не делается — форма могла быть уже закрыта.
    pub(crate) fn refresh_mass_rename(&mut self) {
        let Some(slot) = self.dialogs.last_mut() else {
            return;
        };
        let PendingAction::MassRename(Some(input)) = &slot.pending else {
            return;
        };
        if !matches!(slot.dialog.kind, DialogKind::MassRename) {
            return;
        }
        let fields = slot.dialog.fields();
        let rule = rule_of(&fields);
        let plan = tn_fs::massrename::plan_for(&input.sources, &input.existing, input.sensitivity, &rule);
        slot.dialog.set_prompt(mass_rename_text(&plan));
    }

    /// Выполнить план массового переименования: пары уже проверены моделью. Каждая идёт через
    /// `ops::rename_in_place`, то есть с проверкой имени и в журнал отмены. План с коллизией не
    /// выполняется вовсе: половина переименованных имён хуже, чем ни одного.
    pub(crate) fn apply_mass_rename(
        &mut self,
        fields: &[String],
        input: Option<MassRenameInput>,
    ) -> Outcome {
        let Some(input) = input else {
            return Outcome::Error("dialog-closed".to_string());
        };
        let rule = rule_of(fields);
        let plan = tn_fs::massrename::plan_for(&input.sources, &input.existing, input.sensitivity, &rule);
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

    // Раскладка, синхронизация, слежение, списки

    /// Сделать панель активной (`Левая панель` / `Правая панель`).
    pub fn activate_side(&mut self, side: Side) {
        self.active = side;
    }
}

/// Раздел «Конфигурация» (`tools`): единственный, куда оболочка добавляет
/// динамический пункт — подменю темы из списка семейного кита.
fn is_theme_section(section: usize) -> bool {
    menu::SECTIONS
        .get(section)
        .is_some_and(|section| section.id == "tools")
}
