//! Поиск за пределами окна попаданий: список панелью (`FM-69`) и сохранённые условия (`FM-65`).
//!
//! Обе карточки держатся за одно: у списка попаданий и у сохранённого запроса **одна и та же**
//! структура входа — `SearchQuery`. Панель обязана помнить, чем она собрана, иначе «обновить»
//! перезапускает не то; сохранение кладёт на диск ровно её. Поэтому здесь одно место, где запрос
//! живёт между нажатиями.

use super::*;

use tn_core::entry::{EntryKind, FileEntry};
use tn_fs::search::{Root, SavedQuery, SearchQuery, SearchReport};

/// Список попаданий, показанный панелью (`FM-69`).
///
/// Это не каталог: строки — отчёт поиска, а запрос помнится затем, чтобы «обновить» перезапустило
/// тот же поиск, а не превратило панель в пустой список.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchPanel {
    pub query: SearchQuery,
    pub report: SearchReport,
    /// Номер задачи, если список сейчас пересчитывается.
    pub job: Option<u64>,
}

/// Что начнётся, когда человек назовёт запрос.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryEdit {
    /// Сохранить текущие условия под новым именем.
    Save,
    /// Переименовать запрос с этим номером в списке.
    Rename(usize),
}

impl Shell {
    /// Запрос, из которого собран список, или последний запущенный.
    ///
    /// Список впереди: если панель показывает попадания, «сохранить» и «обновить» должны брать
    /// именно его условия — той же структурой, что лежит в файле запросов.
    pub fn current_query(&self) -> Option<SearchQuery> {
        if let Some(panel) = self.search_panel[self.active.index()].as_ref() {
            return Some(panel.query.clone());
        }
        if self.search.root.as_os_str().is_empty() {
            return None;
        }
        let mut query = SearchQuery::new(self.search.root.clone(), &self.search.mask);
        if !self.search.subdirs {
            query = query.shallow();
        }
        if !self.search.content.is_empty() {
            query = if self.search.regex {
                query.with_regex(&self.search.content)
            } else {
                query.with_content(&self.search.content)
            };
        }
        Some(query)
    }

    /// Строки панели из попаданий: подпись — путь от корня поиска, путь — настоящий (как у ветки
    /// `Ctrl+B`). Файл могли убрать между поиском и показом: строка остаётся, дата — прочерком.
    fn panel_rows(report: &SearchReport, root: &Path) -> Vec<FileEntry> {
        report
            .hits
            .iter()
            .map(|hit| {
                let modified = std::fs::metadata(&hit.path)
                    .ok()
                    .and_then(|meta| meta.modified().ok());
                FileEntry::with_display_name(
                    hit.path.clone(),
                    display_from_root(&hit.path, root),
                    EntryKind::File,
                    hit.size,
                    modified,
                )
            })
            .collect()
    }

    /// Показать попадания панелью. Панель при этом перестаёт быть каталогом до `Esc`,
    /// `Enter` или перехода — и никогда не притворяется им: `.` и `..` в списке нет.
    pub fn search_to_panel(&mut self) -> Outcome {
        let Some(report) = self.search.report.clone() else {
            return Outcome::Error("no-search-results".to_string());
        };
        if report.hits.is_empty() {
            return Outcome::Error("search-empty".to_string());
        }
        let Some(query) = self.current_query() else {
            return Outcome::Error("no-search-query".to_string());
        };
        let side = self.active;
        self.dialog = None;
        self.pending_pick = None;
        let rows = Self::panel_rows(&report, &query.root);
        let hits = rows.len();
        // Отметки прошлого списка к этому отношения не имеют — они про другой набор путей.
        let removed = self.pane_mut(side).clear_marks();
        // Список — не каталог: `..` в нём нет (`FM-69`).
        self.pane_mut(side).set_parent_row(false);
        self.pane_mut(side).set_entries(rows);
        self.search_panel[side.index()] = Some(SearchPanel {
            query,
            report,
            job: None,
        });
        self.search.note = Some(panel_note(hits, removed));
        Outcome::Done
    }

    /// Снять список с панели: строки вернёт чтение каталога, отметки снимутся.
    /// `note` — что случилось, словами: человек читает статус, а не догадывается.
    pub(crate) fn search_panel_off(&mut self, side: Side, note: &str) -> Option<SearchPanel> {
        let panel = self.search_panel[side.index()].take()?;
        let removed = self.pane_mut(side).clear_marks();
        // Панель снова каталог — строка `..` возвращается.
        self.pane_mut(side).set_parent_row(true);
        self.search.note = Some(match removed {
            0 => note.to_string(),
            count => format!("{note} · отметок снято: {count}"),
        });
        Some(panel)
    }

    /// `Esc` в списке: панель снова каталог.
    pub(crate) fn search_panel_close(&mut self, side: Side) -> Outcome {
        if self
            .search_panel_off(side, "список поиска закрыт")
            .is_none()
        {
            return Outcome::Error("no-search-panel".to_string());
        }
        let path = self.pane(side).location().to_path_buf();
        self.request_scan(side, &path, false, false);
        Outcome::Done
    }

    /// `Enter` в списке (вилка A): к файлу в **настоящем** каталоге, а не «внутрь папки из
    /// результата». Список при этом закрывается: он список, а не место.
    pub(crate) fn search_panel_activate(&mut self, side: Side) -> Outcome {
        let Some(path) = self
            .pane(side)
            .cursor_entry()
            .map(|entry| entry.path().to_path_buf())
        else {
            return self.search_panel_close(side);
        };
        let dir = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.pane(side).location().to_path_buf());
        // `load` сам снимет панель, но сперва `navigate` проверит блокировку. Так Enter
        // не теряет список поиска при отказе, а цель ставится уже после очистки старых строк.
        let outcome = self.navigate(side, &dir);
        if !matches!(outcome, Outcome::Done) {
            return outcome;
        }
        self.pane_mut(side).set_cursor_to_path(&path);
        Outcome::Done
    }

    /// «Обновить» в списке — перезапуск того же поиска (`вилка A`): панель не превращается в
    /// пустой каталог. Результат заменит строки, когда придёт (`queue`).
    pub(crate) fn search_panel_refresh(&mut self, side: Side) -> Outcome {
        let Some(panel) = self.search_panel[side.index()].as_ref() else {
            return Outcome::Error("no-search-panel".to_string());
        };
        let query = panel.query.clone();
        let id = self.jobs.enqueue_search(query);
        if let Some(panel) = self.search_panel[side.index()].as_mut() {
            panel.job = Some(id);
        }
        self.search.note = Some("обновляю список поиска".to_string());
        Outcome::Queued(id)
    }

    /// Итог перезапуска: строки заменяются, отметки снимаются, диалог не открывается.
    /// Возвращает `true`, если итог был про список на панели.
    pub(crate) fn apply_panel_search(&mut self, id: u64, report: &SearchReport) -> bool {
        let Some(side) = [Side::Left, Side::Right].into_iter().find(|side| {
            self.search_panel[side.index()]
                .as_ref()
                .is_some_and(|panel| panel.job == Some(id))
        }) else {
            return false;
        };
        let root = self.search_panel[side.index()]
            .as_ref()
            .map(|panel| panel.query.root.clone())
            .unwrap_or_default();
        let rows = Self::panel_rows(report, &root);
        let hits = rows.len();
        self.pane_mut(side).clear_marks();
        self.pane_mut(side).set_entries(rows);
        if let Some(panel) = self.search_panel[side.index()].as_mut() {
            panel.report = report.clone();
            panel.job = None;
        }
        self.search.note = Some(panel_note(hits, 0));
        true
    }

    // ---- Сохранённые запросы (`FM-65`) -----------------------------------

    /// Прочитать файл запросов: при старте и после записи.
    pub(crate) fn load_saved_queries(&mut self) {
        let loaded = tn_fs::search::load_queries(&self.queries_path);
        self.saved_queries = loaded.queries;
        self.queries_note = loaded.note;
    }

    /// Сколько запросов сохранено и как их зовут — для `state`.
    pub fn saved_queries(&self) -> &[SavedQuery] {
        &self.saved_queries
    }

    pub fn queries_note(&self) -> Option<&str> {
        self.queries_note.as_deref()
    }

    /// Путь файла запросов: виден в `state`, подменяется тестом.
    pub fn queries_path(&self) -> &Path {
        &self.queries_path
    }

    pub fn set_queries_path(&mut self, path: PathBuf) {
        self.queries_path = path;
    }

    /// «Сохранить запрос как…»: имя спрашивается, условия берутся текущие.
    pub fn search_save_query(&mut self) -> Outcome {
        let Some(query) = self.current_query() else {
            return Outcome::Error("no-search-query".to_string());
        };
        if self.saved_queries.len() >= tn_fs::search::SAVED_LIMIT {
            return Outcome::Error(format!(
                "saved-queries-limit: {} — больше не сохраняется",
                tn_fs::search::SAVED_LIMIT
            ));
        }
        self.query_edit = Some(QueryEdit::Save);
        self.dialog_open(Dialog::name(NameAction::QuerySave, &suggest_name(&query)))
    }

    /// Дверь из `dialogs.rs`: имя набрано — сохраняем или спрашиваем про замену.
    pub(crate) fn apply_query_save_now(&mut self, text: &str) -> Outcome {
        self.apply_query_save(text)
    }

    /// Дверь из `dialogs.rs`: «да» в вопросе о замене запроса.
    pub(crate) fn store_query_now(&mut self, saved: SavedQuery) -> Outcome {
        self.store_query(saved)
    }

    /// Имя набрано: сохранить или спросить про замену — молча не затираем (вилка C).
    pub(crate) fn apply_query_save(&mut self, text: &str) -> Outcome {
        let name = text.trim();
        if name.is_empty() {
            return Outcome::Error("empty-name".to_string());
        }
        let Some(query) = self.current_query() else {
            return Outcome::Error("no-search-query".to_string());
        };
        let panel = self.pane(self.active).location().to_path_buf();
        let mut saved = SavedQuery::from_query(name, &query, &panel);
        // Панель-список — не место: корень сохраняется путём, даже если путь совпал с каталогом
        // панели. Иначе запущенный запрос молча искал бы «в списке», которого нет.
        if self.search_panel[self.active.index()].is_some() {
            saved.root = Root::Path(query.root.clone());
        }
        if self
            .saved_queries
            .iter()
            .any(|item| item.name == saved.name)
        {
            self.pending_query_save = Some(saved);
            let items = vec![name.to_string()];
            return self.dialog_open(Dialog::confirm(ConfirmAction::QueryReplace, &items));
        }
        self.store_query(saved)
    }

    /// Записать запрос: заменить по имени или добавить, затем файл — целиком.
    pub(crate) fn store_query(&mut self, saved: SavedQuery) -> Outcome {
        let previous = self.saved_queries.clone();
        match self
            .saved_queries
            .iter()
            .position(|item| item.name == saved.name)
        {
            Some(index) => self.saved_queries[index] = saved.clone(),
            None => self.saved_queries.push(saved.clone()),
        }
        if let Err(error) = self.persist_queries() {
            self.saved_queries = previous;
            return Outcome::Error(error);
        }
        self.search.note = Some(format!("запрос сохранён: {}", saved.name));
        Outcome::Done
    }

    /// Предупреждения о резерве не должны пропадать за успешным `Outcome::Done`.
    fn persist_queries(&mut self) -> Result<(), String> {
        let warnings = tn_fs::search::save_queries(&self.queries_path, &self.saved_queries)
            .map_err(|error| error.wire())?;
        self.queries_note = (!warnings.is_empty()).then(|| warnings.join("; "));
        Ok(())
    }

    /// Список сохранённых запросов: `Enter` — запуск, `Delete` — удалить, `Shift+F6` — имя.
    pub fn search_queries(&mut self) -> Outcome {
        if self.saved_queries.is_empty() {
            let mut text = "нет сохранённых запросов".to_string();
            if let Some(note) = &self.queries_note {
                text.push_str(&format!(" · {note}"));
            }
            return self.dialog_open(Dialog::report("Сохранённые запросы", text, None));
        }
        self.pending_pick = Some(PickAction::SavedQuery);
        let items: Vec<String> = self.saved_queries.iter().map(SavedQuery::line).collect();
        let summary = format!(
            "запросов: {} · Enter — запустить, Delete — удалить, Shift+F6 — переименовать",
            items.len()
        );
        self.dialog_open(Dialog::pick("Сохранённые запросы", items, Some(summary)))
    }

    /// Обновить открытый список запросов: строки после удаления или переименования.
    /// Не открывает его, если списка на экране нет, — иначе дверь протокола отвечала бы
    /// «открыт диалог» на действие, которое спрашивало только имя.
    fn refresh_query_list(&mut self) {
        if self.pending_pick != Some(PickAction::SavedQuery) {
            return;
        }
        self.pending_pick = None;
        self.dialog = None;
        if self.saved_queries.is_empty() {
            let note = self.queries_note.clone().unwrap_or_default();
            let mut text = "нет сохранённых запросов".to_string();
            if !note.is_empty() {
                text.push_str(&format!(" · {note}"));
            }
            self.dialog = Some(Dialog::report("Сохранённые запросы", text, None));
            return;
        }
        self.pending_pick = Some(PickAction::SavedQuery);
        let items: Vec<String> = self.saved_queries.iter().map(SavedQuery::line).collect();
        let summary = format!(
            "запросов: {} · Enter — запустить, Delete — удалить, Shift+F6 — переименовать",
            items.len()
        );
        self.dialog = Some(Dialog::pick("Сохранённые запросы", items, Some(summary)));
    }

    /// Строка в списке → номер запроса. Сравнение по строке, а не по номеру строки: список
    /// пересобирается после каждого действия, и номер уехал бы на чужой запрос.
    fn saved_index(&self, line: &str) -> Option<usize> {
        self.saved_queries
            .iter()
            .position(|query| query.line() == line)
    }

    /// Строка списка → имя запроса. Двери протокола зовут по имени: имя стабильно, строка — нет.
    fn name_of_line(&self, line: &str) -> Option<String> {
        let index = self.saved_index(line)?;
        Some(self.saved_queries[index].name.clone())
    }

    /// Имена сохранённых запросов — для дверей и `state`.
    pub fn saved_query_names(&self) -> Vec<String> {
        self.saved_queries
            .iter()
            .map(|query| query.name.clone())
            .collect()
    }

    /// Запуск строкой списка (так зовёт окно).
    pub fn saved_query_run(&mut self, line: &str) -> Outcome {
        match self.name_of_line(line) {
            Some(name) => self.saved_query_run_name(&name),
            None => Outcome::Error("saved-query-unknown".to_string()),
        }
    }

    /// Запуск сохранённого запроса: тот же путь, что `Alt+F7` — очередь, прогресс, `state.search`.
    pub fn saved_query_run_name(&mut self, name: &str) -> Outcome {
        let Some(saved) = self
            .saved_queries
            .iter()
            .find(|query| query.name == name)
            .cloned()
        else {
            return Outcome::Error(format!("saved-query-unknown: {name}"));
        };
        self.dialog = None;
        self.pending_pick = None;
        // «Текущая панель» — это каталог. Список попаданий — не каталог (`FM-69`): запуск
        // с него искал бы не там, где человек думает, и молча.
        if saved.root == Root::Panel && self.search_panel[self.active.index()].is_some() {
            return Outcome::Error(
                "panel-is-list: в панели список поиска, а не каталог; у запроса нет места для «текущей панели»"
                    .to_string(),
            );
        }
        if let Root::Path(path) = &saved.root
            && !path.is_dir()
        {
            // Пропавший каталог называется: пустой отчёт молчал бы о причине.
            return Outcome::Error(format!("no-root: {}", path.display()));
        }
        let panel = self.pane(self.active).location().to_path_buf();
        self.search_run(saved.to_query(&panel))
    }

    /// Удалить запрос из списка (так зовёт окно): запрос — не файл, подтверждения нет.
    pub fn saved_query_delete(&mut self) -> Outcome {
        let Some(line) = self
            .dialog()
            .and_then(|dialog| dialog.picked())
            .map(str::to_string)
        else {
            return Outcome::Error("no-saved-query-picked".to_string());
        };
        match self.name_of_line(&line) {
            Some(name) => self.saved_query_delete_name(&name),
            None => Outcome::Error("saved-query-unknown".to_string()),
        }
    }

    /// Удалить запрос по имени (дверь протокола).
    pub fn saved_query_delete_name(&mut self, name: &str) -> Outcome {
        let Some(index) = self
            .saved_queries
            .iter()
            .position(|query| query.name == name)
        else {
            return Outcome::Error(format!("saved-query-unknown: {name}"));
        };
        let removed = self.saved_queries.remove(index);
        if let Err(error) = self.persist_queries() {
            self.saved_queries.insert(index, removed);
            return Outcome::Error(error);
        }
        self.search.note = Some(format!("запрос удалён: {}", removed.name));
        // Список на экране обновляется молча: дверь отвечает `ok`, а не «открыт диалог».
        self.refresh_query_list();
        Outcome::Done
    }

    /// Переименовать запрос из списка (так зовёт окно): спрашивается только имя.
    pub fn saved_query_rename(&mut self) -> Outcome {
        let Some(line) = self
            .dialog()
            .and_then(|dialog| dialog.picked())
            .map(str::to_string)
        else {
            return Outcome::Error("no-saved-query-picked".to_string());
        };
        let Some(index) = self.saved_index(&line) else {
            return Outcome::Error("saved-query-unknown".to_string());
        };
        let name = self.saved_queries[index].name.clone();
        self.query_edit = Some(QueryEdit::Rename(index));
        self.dialog_open(Dialog::name(NameAction::QueryRename, &name))
    }

    /// Переименовать по имени (дверь протокола): без диалога, файлов не касается.
    pub fn saved_query_rename_name(&mut self, name: &str, new: &str) -> Outcome {
        let Some(index) = self
            .saved_queries
            .iter()
            .position(|query| query.name == name)
        else {
            return Outcome::Error(format!("saved-query-unknown: {name}"));
        };
        self.apply_query_rename(index, new)
    }

    /// Дверь «сохранить запрос»: имя приходит строкой, окно не нужно.
    pub fn search_save_query_named(&mut self, name: &str) -> Outcome {
        if self.saved_queries.len() >= tn_fs::search::SAVED_LIMIT
            && !self
                .saved_queries
                .iter()
                .any(|query| query.name == name.trim())
        {
            return Outcome::Error(format!(
                "saved-queries-limit: {} — больше не сохраняется",
                tn_fs::search::SAVED_LIMIT
            ));
        }
        self.apply_query_save_now(name)
    }

    /// Дверь `search panel off`: снять список с панели, панель снова каталог.
    pub fn search_panel_off_now(&mut self) -> Outcome {
        self.search_panel_close(self.active)
    }

    /// Имя для переименованного запроса: чужое имя не отбираем — это была бы вторая запись с тем
    /// же именем, и какая из них запустится, решал бы порядок.
    pub(crate) fn apply_query_rename(&mut self, index: usize, text: &str) -> Outcome {
        let name = text.trim();
        if name.is_empty() {
            return Outcome::Error("empty-name".to_string());
        }
        if self
            .saved_queries
            .iter()
            .enumerate()
            .any(|(other, query)| other != index && query.name == name)
        {
            return Outcome::Error(format!("name-taken: {name}"));
        }
        let Some(query) = self.saved_queries.get_mut(index) else {
            return Outcome::Error("saved-query-unknown".to_string());
        };
        let old_name = std::mem::replace(&mut query.name, name.to_string());
        if let Err(error) = self.persist_queries() {
            self.saved_queries[index].name = old_name;
            return Outcome::Error(error);
        }
        self.search.note = Some(format!("запрос переименован: {name}"));
        self.refresh_query_list();
        Outcome::Done
    }
}

/// Имя по умолчанию для «сохранить как…»: из маски и текста, без служебных знаков.
fn suggest_name(query: &SearchQuery) -> String {
    let mask: String = query
        .mask
        .chars()
        .filter(|ch| ch.is_alphanumeric() || *ch == '_' || *ch == '-')
        .collect();
    let mask = if mask.is_empty() {
        "все".to_string()
    } else {
        mask
    };
    match query.content.as_deref() {
        Some(text) => {
            let short: String = text.chars().take(16).collect();
            format!("{mask}-{short}")
        }
        None => mask,
    }
}

/// Строка статуса для списка: сколько попаданий и что можно нажать.
fn panel_note(hits: usize, removed: usize) -> String {
    let mut note = format!("список поиска: {hits} · Enter — к файлу, Esc — выйти");
    if removed > 0 {
        note.push_str(&format!(" · снято отметок: {removed}"));
    }
    note
}

/// Подпись строки: путь от корня поиска, компоненты через `/` — как у ветки.
fn display_from_root(path: &Path, root: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    let parts: Vec<String> = relative
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        path.display().to_string()
    } else {
        parts.join("/")
    }
}
