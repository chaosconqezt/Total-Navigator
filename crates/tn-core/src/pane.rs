//! Панель: каталог, строки и курсор.
//! Одна проекция (I2): `rows` — единственный список для рендера, клавиатуры и операций;
//! `entries` (скан) наружу не отдаётся, чтобы никто не построил вторую копию. История
//! принадлежит вкладке, а не окну: у каждой свой путь назад и вперёд, как в TC.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::entry::{EntryKind, FileEntry};
use crate::filter;
use crate::mask::MaskSet;
use crate::sort::{SortKey, SortSpec, compare_entries, extension_of};
use crate::tree::DirectoryTree;

/// Как панель показывает строки: пункты TC «Краткий» (`Ctrl+F1`) и «Подробный»
/// (`Ctrl+F2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewMode {
    /// Только имена: больше строк на экране.
    Brief,
    /// Имена и размеры/время.
    Detailed,
    /// Эскизы: картинки показываются миниатюрами (`Ctrl+Shift+F1`).
    Thumbnails,
}

impl ViewMode {
    pub fn id(self) -> &'static str {
        match self {
            Self::Brief => "brief",
            Self::Detailed => "detailed",
            Self::Thumbnails => "thumbnails",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Pane {
    location: PathBuf,
    /// Была ли прочитана хотя бы одна партия списка. Фоновая вкладка создаётся без I/O,
    /// а при активации запрашивает скан, если ещё не была загружена.
    entries_loaded: bool,
    entries: Vec<FileEntry>,
    rows: Vec<FileEntry>,
    cursor: usize,
    /// Верхняя видимая строка. Не выводится из курсора: колесо прокручивает
    /// список, не двигая курсор (правило TC), но курсор всегда внутри окна.
    scroll: usize,
    filter: String,
    /// Маски исключений: имена, которые на панели не показываются никогда.
    excludes: Vec<String>,
    sort: SortSpec,
    show_hidden: bool,
    /// Как показывать строки: кратко (только имена) или подробно (с размерами).
    view: ViewMode,
    /// Дерево каталогов принадлежит вкладке панели; список файлов при этом не теряется.
    tree: DirectoryTree,
    tree_mode: bool,
    /// «Показать только выделенные объекты»: список сужается до отмеченных.
    marked_only: bool,
    /// Цель курсора из поиска (`Alt+F7`): файл, на который надо встать. Список
    /// приходит из потока чтения, поэтому цель ждёт сборки строк.
    focus: Option<PathBuf>,
    /// Пройденные каталоги; `history_index` — где мы сейчас. Вперёд от индекса
    /// всегда либо пусто, либо отбрасывается при новом переходе.
    history: Vec<PathBuf>,
    history_index: usize,
    /// Отметки живут по пути, а не по строке: сортировка и фильтр их не сдвигают.
    marks: HashSet<PathBuf>,
    /// Откуда тянется диапазон отметок (`Shift+↑/↓`): строка, где диапазон начался.
    /// Пока диапазон не начат, его началом считается курсор — как в TC.
    mark_anchor: Option<usize>,
    /// Отметки такими, какими они были до начала диапазона (`Shift+↑/↓`): без этого снимка
    /// обратный ход не снимал бы отметки — в TC `Shift+↑` после `Shift+↓` сужает выбор.
    range_base: Option<HashSet<PathBuf>>,
    /// Показывать строку `..`. Список попаданий поиска — не каталог, и перехода «наверх»
    /// у него нет: панель, которая притворяется папкой, предлагает уйти в каталог, которого не
    /// показывала. В каталоге флаг всегда `true`.
    show_parent: bool,
}

/// Больше 512 шагов назад никто не ходит, а память конечна.
const HISTORY_LIMIT: usize = 512;

/// Отметить/снять одну строку в множестве отметок; `true` — состояние изменилось.
/// Свободная функция, а не метод: вызывающие обходят строки по `&self.rows`, и `&mut self`
/// поверх этого заимствования не встал бы.
fn set_row_mark(marks: &mut HashSet<PathBuf>, path: &Path, mark: bool) -> bool {
    if mark {
        marks.insert(path.to_path_buf())
    } else {
        marks.remove(path)
    }
}

/// Счёт панели одним проходом: всё, что спрашивают `summary`, `counts` и
/// сводки состояния, собирается здесь один раз, а не каждым методом по себе.
#[derive(Default)]
struct Tally {
    shown: usize,
    total: usize,
    files: usize,
    dirs: usize,
    marked_files: usize,
    marked_dirs: usize,
    marked_count: usize,
    total_bytes: u64,
    /// Байты отмеченных файлов — как в `marked_bytes` (только вид `File`).
    marked_bytes: u64,
    /// Байты отмеченных не-каталогов — как в строке `summary`.
    marked_summary_bytes: u64,
}

impl Tally {
    fn summary_line(&self) -> String {
        format!(
            "{} из {}, файлов: {} из {}, папок: {} из {}",
            size_label(self.marked_summary_bytes),
            size_label(self.total_bytes),
            self.marked_files,
            self.files,
            self.marked_dirs,
            self.dirs
        )
    }
}

/// Вся статистика панели одним проходом — для `state_json` и подобных сводок:
/// раньше `counts`, `summary`, `marked_count` и `marked_bytes` каждый
/// обходил строки сам по себе.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneStats {
    /// Строк без `..` — первое число `counts()`.
    pub shown: usize,
    /// Записей всего, до фильтра.
    pub total: usize,
    pub marked_count: usize,
    /// Байты отмеченных файлов, как `marked_bytes()`.
    pub marked_bytes: u64,
    /// Строка сводки, та же, что строит `summary()`.
    pub summary: String,
}

impl Pane {
    pub fn new(location: PathBuf) -> Self {
        Self {
            excludes: Vec::new(),
            history: vec![location.clone()],
            tree: DirectoryTree::new(location.clone()),
            location,
            entries_loaded: false,
            entries: Vec::new(),
            rows: Vec::new(),
            cursor: 0,
            scroll: 0,
            filter: String::new(),
            sort: SortSpec::default(),
            show_hidden: false,
            view: ViewMode::Detailed,
            tree_mode: false,
            marked_only: false,
            focus: None,
            history_index: 0,
            marks: HashSet::new(),
            mark_anchor: None,
            range_base: None,
            show_parent: true,
        }
    }

    /// Строка `..` есть или нет: `false` — панель показывает список, а не каталог.
    /// Пересобирает список сразу: флаг без пересборки означал бы «строки другие, а вид прежний».
    pub fn set_parent_row(&mut self, show: bool) {
        if self.show_parent == show {
            return;
        }
        self.show_parent = show;
        // Курсор сохраняет путь через `rebuild`: `..` в новый список не попадает
        // и курсор встаёт на первую строку, а последняя запись — на себя же.
        self.rebuild(true);
    }

    pub fn location(&self) -> &Path {
        &self.location
    }

    pub fn needs_initial_scan(&self) -> bool {
        !self.entries_loaded
    }

    /// Новый каталог без записи в историю: строки и курсор начинаются с чистого листа.
    /// Так показываются шаг назад/вперёд и перечитывание — индекс истории уже сдвинут.
    pub fn reset_location(&mut self, location: PathBuf) {
        // Новый каталог — новый список: старый диапазон к нему не относится.
        self.clear_range();
        self.tree.sync_current(location.clone());
        self.location = location;
        self.entries_loaded = false;
        self.entries.clear();
        self.rows.clear();
        self.cursor = 0;
        // Новый каталог — снова каталог: строка `..` возвращается.
        self.show_parent = true;
        // Цель курсора принадлежит каталогу файла: в другом каталоге она не нужна.
        self.focus = None;
    }

    /// Переход пользователя: записывается в историю, «вперёд» отбрасывается.
    pub fn navigate_to(&mut self, location: PathBuf) {
        if self.history.get(self.history_index) == Some(&location) {
            self.reset_location(location);
            return;
        }
        self.history.truncate(self.history_index + 1);
        self.history.push(location.clone());
        if self.history.len() > HISTORY_LIMIT {
            let excess = self.history.len() - HISTORY_LIMIT;
            self.history.drain(..excess);
        }
        self.history_index = self.history.len() - 1;
        self.reset_location(location);
    }

    pub fn history(&self) -> &[PathBuf] {
        &self.history
    }

    pub fn history_index(&self) -> usize {
        self.history_index
    }

    /// История от свежего к старому, как её показывает меню `Alt+↓`.
    /// `all = false` — короткий список, как в TC: повторные заходы и каталоги, внутрь которых
    /// заходили позже, не показываются (побывали в `/a`, потом в `/a/b` — `/a` уходит: это список
    /// мест, а не журнал). `all = true` — журнал целиком (`Alt+Shift+↓`). Берётся только пройденное.
    pub fn history_list(&self, all: bool) -> Vec<PathBuf> {
        let last = self.history_index.min(self.history.len().saturating_sub(1));
        if self.history.is_empty() {
            return Vec::new();
        }
        let mut kept: Vec<PathBuf> = Vec::new();
        for path in self.history[..=last].iter().rev() {
            if all {
                kept.push(path.clone());
                continue;
            }
            if kept.iter().any(|seen| seen == path) {
                continue;
            }
            // Более свежий путь внутри этого — значит, мы туда уже ушли глубже.
            if kept.iter().any(|newer| newer.starts_with(path)) {
                continue;
            }
            kept.push(path.clone());
        }
        kept
    }

    /// Шаг назад: возвращает каталог, который надо показать через `reset_location`.
    pub fn history_back(&mut self) -> Option<PathBuf> {
        if self.history_index == 0 {
            return None;
        }
        self.history_index -= 1;
        self.history.get(self.history_index).cloned()
    }

    pub fn history_forward(&mut self) -> Option<PathBuf> {
        if self.history_index + 1 >= self.history.len() {
            return None;
        }
        self.history_index += 1;
        self.history.get(self.history_index).cloned()
    }

    /// Данные скана. Курсор сохраняется по пути (I1): после сортировки, фильтра и
    /// перечитывания пользователь остаётся на том же файле.
    pub fn set_entries(&mut self, entries: Vec<FileEntry>) {
        self.set_entries_partial(entries);
        self.prune_missing_marks();
    }

    /// Replace the first batch without discarding marks for later batches.
    pub fn set_entries_partial(&mut self, entries: Vec<FileEntry>) {
        self.entries_loaded = true;
        self.entries = entries;
        self.rebuild(true);
    }

    /// Only a completed scan can prove that a marked path disappeared.
    pub fn prune_missing_marks(&mut self) {
        // Нет отметок — чистить нечего, а `alive` на 100 000 имён стоит десятки
        // миллисекунд на каждое завершённое чтение. Проверка до работы, а не после.
        if self.marks.is_empty() {
            return;
        }
        // Отметка исчезнувшего файла — призрак: он попал бы в операцию и упал бы там.
        // Чистим только при замене данных: сортировка и фильтр состав файлов не меняют.
        let alive: HashSet<PathBuf> = self
            .entries
            .iter()
            .map(|entry| entry.path().to_path_buf())
            .collect();
        let before = self.marks.len();
        self.marks.retain(|path| alive.contains(path));
        // Ничего не отвалилось — видимый список уже пересобран при замене
        // данных (`set_entries_partial`/`append_entries`); повторная
        // пересборка с сортировкой на завершении скана — лишняя работа.
        if self.marks.len() != before {
            self.rebuild(true);
        }
    }

    /// Дописать партию прочитанного, не теряя места пользователя.
    /// Так выглядит двухфазная выдача: первая партия — экран, следующие приходят по мере обхода.
    /// Курсор и прокрутка принадлежат пути, поэтому после пересортировки возвращаются на тот же
    /// файл, а не на ту же строку (I22).
    pub fn append_entries(&mut self, entries: Vec<FileEntry>) {
        if entries.is_empty() {
            return;
        }
        let cursor_path = self
            .rows
            .get(self.cursor)
            .map(|entry| entry.path().to_path_buf());
        let scroll = self.scroll;
        self.entries.extend(entries);
        self.rebuild(false);
        if let Some(path) = cursor_path {
            self.set_cursor_to_path(&path);
        }
        // Прокрутку не сбрасываем: список стал длиннее, и «то же место» — это
        // тот же файл, а не та же строка. За пределы списка её приведёт
        // `ensure_visible`, у которого есть окно.
        self.scroll = scroll.min(self.rows.len().saturating_sub(1));
    }

    pub fn rows(&self) -> &[FileEntry] {
        &self.rows
    }

    /// Все имена каталога — без учёта скрытых, фильтра, исключений и «только отмеченные»:
    /// это материал каталога, а не его проекция. Нужно там, где вопрос звучит «имя занято?»
    /// (массовое переименование, проверка коллизий), а не «что видно в списке».
    pub fn all_names(&self) -> Vec<std::ffi::OsString> {
        self.entries
            .iter()
            .filter(|entry| entry.kind() != EntryKind::Parent)
            .map(|entry| entry.name().to_os_string())
            .collect()
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn cursor_entry(&self) -> Option<&FileEntry> {
        self.rows.get(self.cursor)
    }

    pub fn cursor_path(&self) -> Option<&Path> {
        self.cursor_entry().map(FileEntry::path)
    }

    /// Верхняя видимая строка.
    pub fn scroll(&self) -> usize {
        self.scroll
    }

    /// Размер окна в строках с клампом: `(всего строк, видимых)`, пустой список — `None`.
    fn clamped_window(&self, visible: usize) -> Option<(usize, usize)> {
        let rows = self.rows.len();
        (rows > 0).then(|| (rows, visible.max(1).min(rows)))
    }

    /// Курсор остаётся внутри окна: подтянуть за край, когда окно уехало.
    fn keep_cursor_in_window(&mut self, visible: usize) {
        if self.cursor < self.scroll {
            self.cursor = self.scroll;
        } else if self.cursor >= self.scroll + visible {
            self.cursor = self.scroll + visible - 1;
        }
    }

    /// Прокрутка колесом (правило TC): окно едет, курсор остаётся на своём файле,
    /// пока тот виден, и подтягивается за окном, когда иначе уехал бы с экрана.
    pub fn scroll_by(&mut self, delta: isize, visible: usize) {
        let Some((rows, visible)) = self.clamped_window(visible) else {
            self.scroll = 0;
            return;
        };
        let last_top = rows - visible;
        self.scroll = (self.scroll as isize + delta).clamp(0, last_top as isize) as usize;
        self.keep_cursor_in_window(visible);
    }

    /// Поставить окно на строку `top` — то, что делает ползунок полосы панели.
    /// Правило то же, что у колеса: окно не выходит за список, а курсор остаётся внутри окна,
    /// иначе он оказался бы за экраном и стрелки вели бы «в невидимое».
    pub fn scroll_to(&mut self, top: usize, visible: usize) {
        let Some((rows, visible)) = self.clamped_window(visible) else {
            self.scroll = 0;
            return;
        };
        self.scroll = top.min(rows - visible);
        self.keep_cursor_in_window(visible);
    }

    /// Привести окно в порядок: курсор виден, окно не выходит за список.
    pub fn ensure_visible(&mut self, visible: usize) {
        let Some((rows, visible)) = self.clamped_window(visible) else {
            self.scroll = 0;
            return;
        };
        if self.cursor < self.scroll {
            self.scroll = self.cursor;
        } else if self.cursor >= self.scroll + visible {
            self.scroll = self.cursor + 1 - visible;
        }
        self.scroll = self.scroll.min(rows - visible);
    }

    /// Начальная строка окна, которую выставил бы `ensure_visible`, но без
    /// мутации: рендер только смотрит на панель, а клонировать её целиком
    /// (записи, отметки, дерево) ради одного числа не нужно.
    pub fn visible_start(&self, visible: usize) -> usize {
        let Some((rows, visible)) = self.clamped_window(visible) else {
            return 0;
        };
        let mut scroll = self.scroll;
        if self.cursor < scroll {
            scroll = self.cursor;
        } else if self.cursor >= scroll + visible {
            scroll = self.cursor + 1 - visible;
        }
        scroll.min(rows - visible)
    }

    /// Сбросить диапазон `Shift+↑/↓`: якорь и снимок отметок.
    /// Диапазон живёт до первого «постороннего» действия: шага курсора, смены сортировки или
    /// фильтра, массовой операции — иначе `Insert`, движение и `Shift+↓` тянули бы диапазон от
    /// старой отметки, и в операцию попадали бы строки, которых человек не выбирал.
    fn clear_range(&mut self) {
        self.mark_anchor = None;
        self.range_base = None;
    }

    /// Курсор двигается в пределах строк и не выходит за них.
    pub fn move_cursor(&mut self, delta: isize) {
        self.move_cursor_raw(delta);
        self.clear_range();
    }

    /// Движение без сброса диапазона: нужно `extend_marks` (диапазон сам решает,
    /// где якорь) и `Insert`, который уводит курсор на строку ниже, оставляя
    /// начало будущего диапазона (`Shell::advance_after_mark`).
    pub fn move_cursor_keep_anchor(&mut self, delta: isize) {
        self.move_cursor_raw(delta);
    }

    fn move_cursor_raw(&mut self, delta: isize) {
        if self.rows.is_empty() {
            self.cursor = 0;
            return;
        }
        let last = self.rows.len() - 1;
        let next = self.cursor as isize + delta;
        self.cursor = next.clamp(0, last as isize) as usize;
    }

    pub fn set_cursor(&mut self, row: usize) {
        if self.rows.is_empty() {
            self.cursor = 0;
        } else {
            self.cursor = row.min(self.rows.len() - 1);
        }
        self.clear_range();
    }

    pub fn set_cursor_to_path(&mut self, path: &Path) {
        self.clear_range();
        if let Some(index) = self.rows.iter().position(|entry| entry.path() == path) {
            self.cursor = index;
            self.focus = None;
        } else {
            // Строки ещё читаются в потоке: встанем на файл, когда список придёт.
            self.focus = Some(path.to_path_buf());
        }
    }

    /// Сканы каталога завершились, но цель так и не пришла (исчезла или скрыта фильтром).
    pub fn finish_cursor_focus(&mut self) {
        self.focus = None;
    }

    /// Сколько строк показано и сколько записей всего: «показано N из M» для плашки фильтра
    /// Строка `..` не считается — это не запись каталога, а переход наверх;
    /// иначе при включённом фильтре человек видел бы `1 из 1` в пустой панели.
    pub fn counts(&self) -> (usize, usize) {
        let shown = self.rows.iter().filter(|entry| !entry.is_parent()).count();
        (shown, self.entries.len())
    }

    pub fn sort(&self) -> SortSpec {
        self.sort
    }

    pub fn set_sort(&mut self, sort: SortSpec) {
        self.sort = sort;
        // Строки переехали: якорь диапазона теперь указывает на другой файл.
        self.clear_range();
        self.rebuild(true);
    }

    pub fn set_sort_key(&mut self, key: SortKey) {
        let mut next = self.sort;
        if next.key == key && key.has_direction() {
            next.ascending = !next.ascending;
        } else {
            next.key = key;
            next.ascending = true;
        }
        self.set_sort(next);
    }

    pub fn filter(&self) -> &str {
        &self.filter
    }

    pub fn set_filter(&mut self, query: String) {
        self.filter = query;
        // Набор строк изменился — диапазон, начатый до фильтра, недействителен.
        self.clear_range();
        self.rebuild(true);
    }

    /// Режим вида панели (пункты TC «Краткий» / «Подробный»).
    pub fn view(&self) -> ViewMode {
        self.view
    }

    pub fn set_view(&mut self, view: ViewMode) {
        self.view = view;
    }

    /// Включён ли режим дерева вместо списка файлов этой панели.
    pub fn tree_mode(&self) -> bool {
        self.tree_mode
    }

    pub fn toggle_tree_mode(&mut self) -> bool {
        self.tree_mode = !self.tree_mode;
        self.tree_mode
    }

    pub fn directory_tree(&self) -> &DirectoryTree {
        &self.tree
    }

    pub fn directory_tree_mut(&mut self) -> &mut DirectoryTree {
        &mut self.tree
    }

    /// Показаны ли только отмеченные («Показать только выделенные объекты»).
    pub fn marked_only(&self) -> bool {
        self.marked_only
    }

    pub fn set_marked_only(&mut self, value: bool) {
        if self.marked_only == value {
            return;
        }
        self.marked_only = value;
        self.rebuild(true);
    }

    pub fn show_hidden(&self) -> bool {
        self.show_hidden
    }

    pub fn set_show_hidden(&mut self, show: bool) {
        self.show_hidden = show;
        self.rebuild(true);
    }

    // Отметки

    /// Где начался диапазон отметок. `None` — диапазона нет.
    pub fn mark_anchor(&self) -> Option<usize> {
        self.mark_anchor
    }

    /// Отметить диапазон от прежней отметки (или курсора) до новой строки и сдвинуть курсор.
    /// Диапазон считается от **снимка** отметок на момент его начала: обратный ход (`Shift+↑`
    /// после `Shift+↓`) сужает выбор, а не оставляет пройденное, и снимает поставленное им.
    /// Возврат курсора на якорь восстанавливает снимок целиком: якорная строка не остаётся
    /// отмеченной насильно (была отмечена до диапазона — снимок её держит, не была — снята).
    pub fn extend_marks(&mut self, delta: isize) -> usize {
        if self.rows.is_empty() {
            return 0;
        }
        let last = self.rows.len() - 1;
        let target = (self.cursor as isize + delta).clamp(0, last as isize) as usize;
        self.extend_marks_to(target)
    }

    /// Отметить диапазон от якоря (или текущего курсора) до `target` строки
    /// (`Shift+клик` и `Shift+↑/↓`).
    pub fn extend_marks_to(&mut self, target: usize) -> usize {
        if self.rows.is_empty() {
            return 0;
        }
        let anchor = self.mark_anchor.unwrap_or(self.cursor);
        let base = match self.range_base.clone() {
            Some(base) => base,
            None => {
                let base = self.marks.clone();
                self.range_base = Some(base.clone());
                base
            }
        };
        let last = self.rows.len() - 1;
        self.cursor = target.min(last);
        if self.cursor == anchor {
            // Полный обратный ход: диапазон пуст, отметки — ровно снимок начала.
            self.marks = base;
            self.mark_anchor = Some(anchor);
            return 0;
        }
        let (low, high) = if anchor <= self.cursor {
            (anchor, self.cursor)
        } else {
            (self.cursor, anchor)
        };
        // Сначала возвращаем состояние «до диапазона», потом отмечаем текущий.
        self.marks = base;
        for row in low..=high {
            let Some(entry) = self.rows.get(row) else {
                continue;
            };
            // `..` не отмечается никогда: он не файл и не каталог для операции.
            if entry.kind() == EntryKind::Parent {
                continue;
            }
            self.marks.insert(entry.path().to_path_buf());
        }
        self.mark_anchor = Some(anchor);
        // Для `state` и тестов: сколько строк отмечено диапазоном.
        high.saturating_sub(low)
    }

    /// Отметить/снять строку под курсором. `..` отметить нельзя: это переход, а не файл.
    pub fn toggle_mark_at_cursor(&mut self) -> bool {
        let Some(path) = self
            .rows
            .get(self.cursor)
            .map(|entry| (entry.kind(), entry.path().to_path_buf()))
        else {
            return false;
        };
        if path.0 == EntryKind::Parent {
            return false;
        }
        let marked = self.toggle_mark_path(&path.1);
        if marked {
            // Отметка `Insert` — начало диапазона: следующий `Shift+↓`
            // продолжит выбор отсюда, а не от курсора после сдвига.
            self.mark_anchor = Some(self.cursor);
            self.range_base = None;
        } else {
            // Снятие отметки обрывает диапазон, чтобы `Shift+↓` не вернул её назад.
            self.clear_range();
        }
        marked
    }

    /// Переключить отметку на указанной строке без сдвига курсора (`Ctrl+клик`).
    pub fn toggle_mark_at_row(&mut self, row: usize) -> bool {
        if self.rows.is_empty() {
            return false;
        }
        self.cursor = row.min(self.rows.len() - 1);
        self.toggle_mark_at_cursor()
    }

    pub fn toggle_mark_path(&mut self, path: &Path) -> bool {
        let path = path.to_path_buf();
        if self.marks.remove(&path) {
            if self.marked_only {
                self.rebuild(true);
            }
            false
        } else {
            self.marks.insert(path);
            true
        }
    }

    pub fn set_marked(&mut self, path: &Path, marked: bool) {
        let path = path.to_path_buf();
        if marked {
            self.marks.insert(path);
        } else if self.marks.remove(&path) && self.marked_only {
            self.rebuild(true);
        }
    }

    pub fn is_marked(&self, path: &Path) -> bool {
        self.marks.contains(path)
    }

    pub fn is_marked_row(&self, row: usize) -> bool {
        self.rows
            .get(row)
            .map(|entry| self.marks.contains(entry.path()))
            .unwrap_or(false)
    }

    /// Общий цикл отметок: строки по предикату получают или теряют отметку;
    /// счётчик — только реально изменившиеся. Диапазон сбрасывается всегда.
    fn change_marks(&mut self, marked: bool, keep: impl Fn(&FileEntry) -> bool) -> usize {
        self.clear_range();
        let mut count = 0;
        for entry in &self.rows {
            if !keep(entry) {
                continue;
            }
            if set_row_mark(&mut self.marks, entry.path(), marked) {
                count += 1;
            }
        }
        if !marked && count > 0 && self.marked_only {
            self.rebuild(true);
        }
        count
    }

    /// Расширение строки под курсором в нижнем регистре: база для «то же расширение».
    fn cursor_extension(&self) -> Option<String> {
        self.rows
            .get(self.cursor)
            .and_then(|entry| extension_of(entry.display()).map(str::to_lowercase))
    }

    fn same_extension(entry: &FileEntry, extension: &str) -> bool {
        extension_of(entry.display()).map(str::to_lowercase).as_deref() == Some(extension)
    }

    /// Маска применяется к тому, что видно: скрытые и отфильтрованные строки не задеваются.
    pub fn mark_mask(&mut self, mask: &str) -> usize {
        let set = MaskSet::parse(mask);
        self.change_marks(true, |entry| {
            entry.kind() != EntryKind::Parent && set.matches(entry.display())
        })
    }

    pub fn unmark_mask(&mut self, mask: &str) -> usize {
        let set = MaskSet::parse(mask);
        self.change_marks(false, |entry| set.matches(entry.display()))
    }

    /// Отметить всё видимое.
    pub fn mark_all(&mut self) -> usize {
        self.change_marks(true, |entry| entry.kind() != EntryKind::Parent)
    }

    pub fn clear_marks(&mut self) -> usize {
        self.clear_range();
        let count = self.marks.len();
        self.marks.clear();
        if count > 0 && self.marked_only {
            self.rebuild(true);
        }
        count
    }

    /// Инвертировать видимое: скрытое остаётся как было — его не видно, значит не считается.
    pub fn invert_marks(&mut self) -> usize {
        self.clear_range();
        let mut count = 0;
        let mut removed = false;
        let paths: Vec<PathBuf> = self
            .rows
            .iter()
            .filter(|entry| entry.kind() != EntryKind::Parent)
            .map(|entry| entry.path().to_path_buf())
            .collect();
        for path in paths {
            if self.marks.remove(&path) {
                count += 1;
                removed = true;
            } else {
                self.marks.insert(path);
                count += 1;
            }
        }
        if removed && self.marked_only {
            self.rebuild(true);
        }
        count
    }

    /// Отметить всё с тем же расширением, что у строки под курсором (Alt+Num +).
    pub fn mark_same_extension_as_cursor(&mut self) -> usize {
        match self.cursor_extension() {
            Some(extension) => self.change_marks(true, |entry| {
                entry.kind() != EntryKind::Parent && Self::same_extension(entry, &extension)
            }),
            None => {
                self.clear_range();
                0
            }
        }
    }

    pub fn unmark_same_extension_as_cursor(&mut self) -> usize {
        match self.cursor_extension() {
            Some(extension) => {
                self.change_marks(false, |entry| Self::same_extension(entry, &extension))
            }
            None => {
                self.clear_range();
                0
            }
        }
    }

    /// «Выделить всё (файлы/папки)» — только файлы: каталоги не трогаем.
    pub fn mark_files(&mut self) -> usize {
        self.change_marks(true, |entry| entry.kind() == EntryKind::File)
    }

    /// «Снять всё выделение (файлы/папки)» — только у файлов.
    pub fn unmark_files(&mut self) -> usize {
        self.change_marks(false, |entry| entry.kind() == EntryKind::File)
    }

    /// «Инвертировать выделение (файлы/папки)» — только у файлов.
    pub fn invert_files(&mut self) -> usize {
        self.clear_range();
        let mut count = 0;
        let mut removed = false;
        for entry in &self.rows {
            if entry.kind() != EntryKind::File {
                continue;
            }
            let path = entry.path().to_path_buf();
            if self.marks.remove(&path) {
                removed = true;
            } else {
                self.marks.insert(path);
                count += 1;
            }
        }
        if removed && self.marked_only {
            self.rebuild(true);
        }
        count
    }

    /// Следующая отмеченная строка после курсора (с переносом через край).
    pub fn next_marked(&mut self) -> Option<usize> {
        let len = self.rows.len();
        if len == 0 {
            return None;
        }
        for step in 1..=len {
            let index = (self.cursor + step) % len;
            if self.marks.contains(self.rows[index].path()) {
                self.cursor = index;
                return Some(index);
            }
        }
        None
    }

    /// Предыдущая отмеченная строка до курсора (с переносом через край).
    pub fn previous_marked(&mut self) -> Option<usize> {
        let len = self.rows.len();
        if len == 0 {
            return None;
        }
        for step in 1..=len {
            let index = (self.cursor + len - step) % len;
            if self.marks.contains(self.rows[index].path()) {
                self.cursor = index;
                return Some(index);
            }
        }
        None
    }

    /// Отметки как список путей — «Сохранить выделение».
    pub fn mark_paths(&self) -> Vec<PathBuf> {
        self.marked()
            .iter()
            .map(|entry| entry.path().to_path_buf())
            .collect()
    }

    /// «Восстановить выделение»: отметить то, что ещё существует в списке.
    pub fn restore_marks(&mut self, paths: &[PathBuf]) -> usize {
        let alive: HashSet<&Path> = self
            .rows
            .iter()
            .filter(|entry| entry.kind() != EntryKind::Parent)
            .map(|entry| entry.path())
            .collect();
        // Считаются восстановленные, а не только новые: если отметка уже стояла,
        // выделение всё равно восстановлено, и «ничего не вернулось» было бы
        // ложью при полном совпадении набора.
        let mut count = 0;
        for path in paths {
            if alive.contains(path.as_path()) {
                self.marks.insert(path.clone());
                count += 1;
            }
        }
        count
    }

    /// Имя файла без расширения, приведённое к нижнему регистру.
    fn stem_key(display: &str) -> String {
        match display.rsplit_once('.') {
            Some((stem, _)) if !stem.is_empty() => stem.to_lowercase(),
            _ => display.to_lowercase(),
        }
    }

    /// Отметить файлы с тем же именем, что у курсора, но любым расширением («Выделить все файлы
    /// по имени» в TC). Каталоги не трогаем: пункт говорит «файлы», и папка `build` не отметится.
    pub fn mark_same_name_as_cursor(&mut self) -> usize {
        self.mark_by_cursor_name(false, true)
    }

    pub fn unmark_same_name_as_cursor(&mut self) -> usize {
        self.mark_by_cursor_name(false, false)
    }

    /// То же, но имя сравнивается вместе с расширением — без учёта регистра
    /// («Выделить все файлы по имени+расширению»).
    pub fn mark_same_name_and_extension_as_cursor(&mut self) -> usize {
        self.mark_by_cursor_name(true, true)
    }

    pub fn unmark_same_name_and_extension_as_cursor(&mut self) -> usize {
        self.mark_by_cursor_name(true, false)
    }

    fn mark_by_cursor_name(&mut self, with_extension: bool, mark: bool) -> usize {
        let Some(entry) = self.rows.get(self.cursor) else {
            return 0;
        };
        if entry.kind() != EntryKind::File {
            return 0;
        }
        let key = if with_extension {
            entry.display().to_lowercase()
        } else {
            Self::stem_key(entry.display())
        };
        let mut count = 0;
        for candidate in &self.rows {
            if candidate.kind() != EntryKind::File {
                continue;
            }
            let same = if with_extension {
                candidate.display().to_lowercase() == key
            } else {
                Self::stem_key(candidate.display()) == key
            };
            if !same {
                continue;
            }
            if set_row_mark(&mut self.marks, candidate.path(), mark) {
                count += 1;
            }
        }
        count
    }

    /// Маски исключений: имена, которые не показываются никогда.
    pub fn set_excludes(&mut self, masks: Vec<String>) {
        self.excludes = masks;
        self.rebuild(true);
    }

    pub fn excludes(&self) -> &[String] {
        &self.excludes
    }

    /// «Выделить все файлы с этим путём» — файлы того же каталога, что и строка под курсором.
    /// Осмысленно в ветке (`Ctrl+B`): там строки из разных каталогов лежат рядом, и «этот путь» —
    /// единственный способ выбрать весь каталог. В обычном виде путь у всех один, поэтому команда
    /// отмечает всё — это честно, а не пустой ход.
    pub fn mark_same_parent(&mut self) -> usize {
        self.mark_by_cursor_parent(true)
    }

    /// «Снять всё выделение с этим путём».
    pub fn unmark_same_parent(&mut self) -> usize {
        self.mark_by_cursor_parent(false)
    }

    fn mark_by_cursor_parent(&mut self, mark: bool) -> usize {
        let Some(parent) = self
            .rows
            .get(self.cursor)
            .map(|entry| entry.path().parent().map(Path::to_path_buf))
        else {
            return 0;
        };
        let Some(parent) = parent else {
            return 0;
        };
        let mut count = 0;
        for candidate in &self.rows {
            if candidate.kind() != EntryKind::File {
                continue;
            }
            if candidate.path().parent() != Some(parent.as_path()) {
                continue;
            }
            if set_row_mark(&mut self.marks, candidate.path(), mark) {
                count += 1;
            }
        }
        count
    }

    /// Отмеченные — в порядке строк, а не в порядке салата из `HashSet`.
    pub fn marked(&self) -> Vec<&FileEntry> {
        self.rows
            .iter()
            .filter(|entry| entry.kind() != EntryKind::Parent && self.marks.contains(entry.path()))
            .collect()
    }

    /// Отмеченные каталоги в порядке строк, с ограничением материалации.
    /// Возвращаемый счётчик — сколько корней не вошло в `limit`.
    pub fn marked_directories_limited(&self, limit: usize) -> (Vec<PathBuf>, usize) {
        let mut paths = Vec::with_capacity(limit.min(64));
        let mut omitted = 0usize;
        for entry in &self.rows {
            if entry.kind() == EntryKind::Parent
                || !entry.is_dir()
                || !self.marks.contains(entry.path())
            {
                continue;
            }
            if paths.len() < limit {
                paths.push(entry.path().to_path_buf());
            } else {
                omitted = omitted.saturating_add(1);
            }
        }
        (paths, omitted)
    }

    pub fn marked_count(&self) -> usize {
        self.rows
            .iter()
            .filter(|entry| entry.kind() != EntryKind::Parent && self.marks.contains(entry.path()))
            .count()
    }

    /// Сводка панели для нижней полосы, как в TC: `0 Кб из 243 Кб, файлов: 0 из 5, папок: 0 из 4` —
    /// отмеченное «из» всего. Считается по видимым строкам: скрытое фильтром или `Ctrl+H` не
    /// участвует, иначе сумма спорила бы с тем, что видно на экране.
    pub fn summary(&self) -> String {
        self.tally().summary_line()
    }

    /// Вся статистика одним проходом — см. `PaneStats`.
    pub fn stats(&self) -> PaneStats {
        let tally = self.tally();
        PaneStats {
            shown: tally.shown,
            total: tally.total,
            marked_count: tally.marked_count,
            marked_bytes: tally.marked_bytes,
            summary: tally.summary_line(),
        }
    }

    fn tally(&self) -> Tally {
        let mut tally = Tally {
            total: self.entries.len(),
            ..Tally::default()
        };
        for entry in &self.rows {
            if entry.kind() == EntryKind::Parent {
                continue;
            }
            tally.shown += 1;
            let marked = self.marks.contains(entry.path());
            if marked {
                tally.marked_count += 1;
            }
            if entry.is_dir() {
                tally.dirs += 1;
                if marked {
                    tally.marked_dirs += 1;
                }
                continue;
            }
            tally.files += 1;
            tally.total_bytes += entry.size();
            if marked {
                tally.marked_files += 1;
                tally.marked_summary_bytes += entry.size();
                if entry.kind() == EntryKind::File {
                    tally.marked_bytes += entry.size();
                }
            }
        }
        tally
    }

    /// Байты отмеченных файлов: каталоги в сумму не входят, их размер считается отдельно.
    pub fn marked_bytes(&self) -> u64 {
        self.rows
            .iter()
            .filter(|entry| entry.kind() == EntryKind::File && self.marks.contains(entry.path()))
            .map(FileEntry::size)
            .sum()
    }

    /// Пересобрать проекцию. `keep_cursor` — сохранять позицию по пути.
    fn rebuild(&mut self, keep_cursor: bool) {
        let previous = if keep_cursor {
            self.rows
                .get(self.cursor)
                .map(|entry| entry.path().to_path_buf())
        } else {
            None
        };
        let previous_index = self.cursor;

        // Запросы фильтра и исключений готовятся один раз на пересборку,
        // а не на каждую строку.
        let prepared = filter::PreparedFilter::new(&self.filter);
        let excludes: Vec<filter::PreparedFilter> = self
            .excludes
            .iter()
            .map(|mask| filter::PreparedFilter::new(mask))
            .collect();

        let mut rows: Vec<FileEntry> = self
            .entries
            .iter()
            .filter(|entry| self.show_hidden || !entry.is_hidden())
            .filter(|entry| prepared.matches(entry.display()))
            // Список исключений — тоже маска, поэтому проверка та же.
            .filter(|entry| {
                excludes.is_empty()
                    || !excludes
                        .iter()
                        .any(|exclude| exclude.matches(entry.display()))
            })
            .filter(|entry| !self.marked_only || self.marks.contains(entry.path()))
            .cloned()
            .collect();

        rows.sort_by(|a, b| compare_entries(a, b, &self.sort));
        if self.show_parent {
            rows.insert(0, FileEntry::parent_row(&self.location));
        }

        self.rows = rows;

        // Цель из поиска важнее прежней строки: пользователь шёл к файлу. Не снимаем её,
        // пока не пришли все партии: большой каталог может содержать цель позже.
        if let Some(target) = self.focus.as_ref()
            && let Some(index) = self.rows.iter().position(|entry| entry.path() == target)
        {
            self.focus = None;
            self.cursor = index;
            self.scroll = 0;
            return;
        }
        // Файла в списке нет (удалён / скрыт фильтром) — цель будет снята по окончании скана.
        let found =
            previous.and_then(|path| self.rows.iter().position(|entry| entry.path() == path));
        self.cursor = match found {
            Some(index) => index,
            None => previous_index.min(self.rows.len().saturating_sub(1)),
        };
        // Окно прокрутки не должно остаться за концом нового списка.
        self.scroll = self.scroll.min(self.rows.len().saturating_sub(1));
    }
}

/// Короткий размер для сводки: `243 Кб`, `1.2 Мб`, `512 Б` — правило одно на всё приложение
/// (`tn_core::units::size_text`), иначе рядом живут `1.5 KiB` и `1.5 Мб`.
fn size_label(bytes: u64) -> String {
    crate::units::size_text(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::EntryKind;

    fn entry(name: &str) -> FileEntry {
        FileEntry::new(
            PathBuf::from("/tmp").join(name),
            EntryKind::File,
            0,
            None,
            None,
        )
    }

    fn dir(name: &str) -> FileEntry {
        FileEntry::new(
            PathBuf::from("/tmp").join(name),
            EntryKind::Dir,
            0,
            None,
            None,
        )
    }

    fn pane() -> Pane {
        let mut pane = Pane::new(PathBuf::from("/tmp"));
        pane.set_entries(vec![entry("beta.txt"), dir("alpha"), entry("gamma.rs")]);
        pane
    }

    #[test]
    fn tree_mode_belongs_to_one_pane_and_tracks_its_location() {
        let mut left = Pane::new(PathBuf::from("/work/project/src"));
        let right = Pane::new(PathBuf::from("/other"));
        assert!(!left.tree_mode());
        assert!(!right.tree_mode());
        assert!(left.toggle_tree_mode());
        assert!(left.tree_mode());
        assert!(
            !right.tree_mode(),
            "режим левой панели не включает дерево справа"
        );

        left.navigate_to(PathBuf::from("/work/project/tests"));
        assert_eq!(
            left.directory_tree().current(),
            Path::new("/work/project/tests")
        );
        assert_eq!(
            left.directory_tree().selected(),
            Path::new("/work/project/tests")
        );
    }

    /// Перенос по кругу — это не «шаг назад/вперёд», а полный круг.
    /// Отметка одна и стоит **перед** курсором: дойти до неё можно только пройдя весь список.
    /// Прежний тест отмечал все строки, и подмена «кольца» на «один шаг» оставалась незамеченной.
    #[test]
    fn one_mark_behind_the_cursor_is_reached_by_a_full_ring() {
        let mut pane = pane();
        let len = pane.rows().len();
        assert!(len >= 3, "строки есть: {len}");
        pane.set_cursor_to_path(Path::new("/tmp/beta.txt"));
        let marked = pane.cursor();
        assert!(pane.toggle_mark_at_cursor(), "отметка встала");

        // Курсор — на строке после отмеченной; вперёд до неё только кругом.
        pane.set_cursor((marked + 1) % len);
        assert_eq!(pane.next_marked(), Some(marked), "вперёд через край");

        // Обратно: отметка после курсора, идём назад.
        pane.set_marked(Path::new("/tmp/beta.txt"), false);
        pane.toggle_mark_path(Path::new("/tmp/gamma.rs"));
        let target = pane
            .rows()
            .iter()
            .position(|row| row.path() == Path::new("/tmp/gamma.rs"))
            .expect("строка на месте");
        pane.set_cursor((target + len - 1) % len);
        assert_eq!(pane.previous_marked(), Some(target), "назад через край");
    }

    /// Единственная отметка — под курсором: кольцо из одной строки.
    /// `next_marked` обязан ответить «вот она», а не «ничего не отмечено», иначе `Num++` на
    /// отмеченной строке врал бы. Мутация «круг без последнего шага» проходила именно здесь.
    #[test]
    fn a_ring_of_one_stays_where_it_is() {
        let mut pane = pane();
        pane.set_cursor_to_path(Path::new("/tmp/beta.txt"));
        let marked = pane.cursor();
        pane.toggle_mark_at_cursor();
        assert_eq!(pane.next_marked(), Some(marked), "отметка — под курсором");
        assert_eq!(pane.previous_marked(), Some(marked), "и назад тоже она");
        assert_eq!(pane.cursor(), marked, "курсор не уехал");
    }

    /// Нет отметок — «нечего искать» и для `previous_marked`, не только для `next`: мутация «найти
    /// любую строку вместо отмеченной» проходила, потому что счётчик проверялся только у `next`.
    #[test]
    fn both_mark_moves_say_there_is_nothing_to_find() {
        let mut pane = pane();
        assert_eq!(pane.next_marked(), None);
        assert_eq!(pane.previous_marked(), None, "и назад тоже — не падение");
        assert_eq!(pane.cursor(), 0, "курсор не сдвинулся");
    }

    /// Панель из `n` файлов: удобно для проверки окна прокрутки.
    fn long_pane(n: usize) -> Pane {
        let mut pane = Pane::new(PathBuf::from("/tmp"));
        let entries: Vec<FileEntry> = (0..n)
            .map(|index| entry(&format!("f{index:02}.txt")))
            .collect();
        pane.set_entries(entries);
        pane
    }

    #[test]
    fn marking_by_name_takes_files_only_and_ignores_the_extension() {
        let mut pane = Pane::new(PathBuf::from("/tmp"));
        pane.set_entries(vec![
            entry("readme.txt"),
            entry("readme.md"),
            dir("readme"),
            entry("other.txt"),
        ]);
        // Строка 0 — «..»: встаём на файл по пути, а не по номеру.
        pane.set_cursor_to_path(Path::new("/tmp/readme.txt"));
        assert_eq!(pane.mark_same_name_as_cursor(), 2, "два файла readme.*");
        assert_eq!(pane.marked_count(), 2, "каталог readme не отмечен");
        assert_eq!(pane.unmark_same_name_as_cursor(), 2);
        assert_eq!(pane.marked_count(), 0);
    }

    #[test]
    fn marking_by_name_and_extension_ignores_the_case_only() {
        let mut pane = Pane::new(PathBuf::from("/tmp"));
        pane.set_entries(vec![
            entry("Readme.txt"),
            entry("readme.txt"),
            entry("readme.md"),
        ]);
        pane.set_cursor_to_path(Path::new("/tmp/Readme.txt"));
        assert_eq!(pane.mark_same_name_and_extension_as_cursor(), 2);
        // Курсор на каталоге — отмечать по имени нечего.
        let mut pane = Pane::new(PathBuf::from("/tmp"));
        pane.set_entries(vec![dir("readme"), entry("readme.txt")]);
        assert_eq!(pane.mark_same_name_as_cursor(), 0);
    }

    /// Сводка — счёт «отмечено из всего», как в первой версии и в TC.
    #[test]
    fn the_summary_counts_marked_against_total_by_size_files_and_folders() {
        let mut pane = Pane::new(PathBuf::from("/tmp"));
        pane.set_entries(vec![
            FileEntry::new(
                PathBuf::from("/tmp/one.bin"),
                EntryKind::File,
                243 * 1024,
                None,
                None,
            ),
            FileEntry::new(
                PathBuf::from("/tmp/two.txt"),
                EntryKind::File,
                1024,
                None,
                None,
            ),
            dir("alpha"),
            dir("beta"),
        ]);
        // Пусто в отметках — ноль слева, всё справа.
        assert_eq!(
            pane.summary(),
            "0 Б из 244 Кб, файлов: 0 из 2, папок: 0 из 2"
        );
        pane.toggle_mark_path(Path::new("/tmp/one.bin"));
        assert_eq!(
            pane.summary(),
            "243 Кб из 244 Кб, файлов: 1 из 2, папок: 0 из 2"
        );
        // Каталог в сумму байтов не идёт: у него нет своего размера.
        pane.toggle_mark_path(Path::new("/tmp/alpha"));
        assert_eq!(
            pane.summary(),
            "243 Кб из 244 Кб, файлов: 1 из 2, папок: 1 из 2"
        );
    }

    #[test]
    fn marked_only_projection_drops_rows_unmarked_by_bulk_actions() {
        let mut pane = Pane::new(PathBuf::from("/tmp"));
        pane.set_entries(vec![entry("a.txt"), entry("b.txt"), dir("sub")]);
        pane.toggle_mark_path(Path::new("/tmp/a.txt"));
        pane.toggle_mark_path(Path::new("/tmp/sub"));
        pane.set_marked_only(true);
        assert_eq!(pane.rows().len(), 3, "`..`, a.txt и sub");
        pane.unmark_files();
        assert_eq!(pane.rows().len(), 2, "снятый файл ушёл из проекции");
        pane.clear_marks();
        assert_eq!(pane.rows().len(), 1, "остался только `..`");
    }

    #[test]
    fn hiding_the_parent_row_keeps_the_cursor_on_the_same_entry() {
        let mut pane = Pane::new(PathBuf::from("/tmp"));
        pane.set_entries(vec![dir("alpha"), dir("beta")]);
        pane.set_cursor(pane.rows().len() - 1);
        pane.set_parent_row(false);
        assert_eq!(pane.cursor_path(), Some(Path::new("/tmp/beta")));
        pane.set_parent_row(true);
        pane.set_cursor(0);
        pane.set_parent_row(false);
        assert_eq!(pane.cursor_path(), Some(Path::new("/tmp/alpha")));
    }

    #[test]
    fn stats_matches_the_individual_counters() {
        let mut pane = Pane::new(PathBuf::from("/tmp"));
        pane.set_entries(vec![
            FileEntry::new(
                PathBuf::from("/tmp/one.bin"),
                EntryKind::File,
                248_000,
                None,
                None,
            ),
            FileEntry::new(
                PathBuf::from("/tmp/two.txt"),
                EntryKind::File,
                1024,
                None,
                None,
            ),
            dir("alpha"),
            dir("beta"),
        ]);
        pane.toggle_mark_path(Path::new("/tmp/one.bin"));
        pane.toggle_mark_path(Path::new("/tmp/alpha"));

        let stats = pane.stats();
        assert_eq!(stats.shown, pane.counts().0);
        assert_eq!(stats.total, pane.counts().1);
        assert_eq!(stats.marked_count, pane.marked_count());
        assert_eq!(stats.marked_bytes, pane.marked_bytes());
        assert_eq!(stats.summary, pane.summary());
    }

    #[test]
    fn the_summary_ignores_the_parent_row() {
        let pane = Pane::new(PathBuf::from("/tmp"));
        // Только `..` — считать нечего.
        assert_eq!(pane.summary(), "0 Б из 0 Б, файлов: 0 из 0, папок: 0 из 0");
    }

    #[test]
    fn the_wheel_scrolls_the_window_and_drags_the_cursor_only_when_it_would_leave_it() {
        let mut pane = long_pane(20);
        pane.set_cursor(5);
        pane.ensure_visible(10);
        assert_eq!(pane.scroll(), 0, "курсор 5 виден в окне 0..10");

        pane.scroll_by(3, 10);
        assert_eq!(pane.scroll(), 3, "окно уехало на 3 строки");
        assert_eq!(pane.cursor(), 5, "курсор всё ещё виден — он не двигался");

        // За край окно не уходит, а курсор подтягивается за ним.
        pane.scroll_by(1000, 10);
        assert_eq!(pane.scroll(), 21 - 10, "21 строка с «..», окно в 10");
        assert_eq!(pane.cursor(), 11, "курсор встал на первую строку окна");

        pane.scroll_by(-1000, 10);
        assert_eq!(pane.scroll(), 0);
        assert_eq!(pane.cursor(), 9, "и на последнюю, когда окно ушло наверх");
    }

    #[test]
    fn the_window_keeps_the_cursor_visible_by_itself() {
        let mut pane = long_pane(30);
        pane.set_cursor(25);
        pane.ensure_visible(10);
        assert_eq!(pane.scroll(), 16, "25-я строка видна в окне 16..26");
        pane.set_cursor(3);
        pane.ensure_visible(10);
        assert_eq!(pane.scroll(), 3, "курсор выше окна — окно подтянулось");
        // Колесо не может уехать так, чтобы курсор оказался вне окна.
        pane.scroll_by(1000, 10);
        assert!(pane.cursor() >= pane.scroll());
        assert!(pane.cursor() < pane.scroll() + 10);
    }

    #[test]
    fn a_shorter_list_does_not_leave_the_window_beyond_the_end() {
        let mut pane = long_pane(30);
        pane.scroll_by(20, 10);
        assert_eq!(pane.scroll(), 20);
        pane.set_entries(vec![entry("only.txt")]);
        assert_eq!(
            pane.scroll(),
            1,
            "в списке две строки — окно не дальше второй"
        );
    }

    #[test]
    fn parent_row_is_always_first_and_cursor_starts_on_it() {
        let pane = pane();
        assert!(pane.rows()[0].is_parent());
        assert_eq!(pane.cursor(), 0);
    }

    #[test]
    fn folders_go_before_files_then_name_order() {
        let pane = pane();
        let names: Vec<&str> = pane.rows().iter().map(FileEntry::display).collect();
        assert_eq!(names, vec!["..", "alpha", "beta.txt", "gamma.rs"]);
    }

    #[test]
    fn cursor_stays_on_same_path_after_sort() {
        let mut pane = pane();
        pane.set_cursor(2); // beta.txt
        let path = pane.cursor_path().unwrap().to_path_buf();
        pane.set_sort(SortSpec {
            key: SortKey::Size,
            ascending: false,
            ..SortSpec::default()
        });
        assert_eq!(pane.cursor_path(), Some(path.as_path()));
    }

    #[test]
    fn filter_hides_rows_but_keeps_cursor_valid() {
        let mut pane = pane();
        pane.set_cursor(3);
        pane.set_filter("gam".to_string());
        assert_eq!(pane.rows().len(), 2, ".. и gamma.rs");
        assert!(pane.cursor() < pane.rows().len());
    }

    #[test]
    fn hidden_entries_follow_the_flag() {
        let mut pane = Pane::new(PathBuf::from("/tmp"));
        pane.set_entries(vec![entry(".secret"), entry("visible")]);
        assert_eq!(pane.rows().len(), 2, ".. и visible");
        pane.set_show_hidden(true);
        assert_eq!(pane.rows().len(), 3);
    }

    #[test]
    fn marks_stay_on_files_after_resort_and_never_on_parent_row() {
        let mut pane = Pane::new(PathBuf::from("/tmp"));
        pane.set_entries(vec![
            FileEntry::new(PathBuf::from("/tmp/a.txt"), EntryKind::File, 10, None, None),
            FileEntry::new(PathBuf::from("/tmp/b.txt"), EntryKind::File, 20, None, None),
            FileEntry::new(PathBuf::from("/tmp/c"), EntryKind::Dir, 0, None, None),
        ]);

        // Курсор на «..» — отметить его нельзя.
        pane.set_cursor(0);
        assert!(!pane.toggle_mark_at_cursor());
        assert_eq!(pane.marked_count(), 0);

        pane.mark_mask("*.txt");
        assert_eq!(pane.marked_count(), 2);
        assert_eq!(pane.marked_bytes(), 30);

        // Сортировка по размеру: отметки едут за путями, порядок — порядок строк.
        pane.set_sort_key(SortKey::Size);
        let names: Vec<&str> = pane.marked().iter().map(|e| e.display()).collect();
        assert_eq!(names, vec!["a.txt", "b.txt"]);
        // Повторное нажатие той же сортировки разворачивает направление.
        pane.set_sort_key(SortKey::Size);
        let names: Vec<&str> = pane.marked().iter().map(|e| e.display()).collect();
        assert_eq!(names, vec!["b.txt", "a.txt"]);
        assert_eq!(pane.marked_bytes(), 30);
    }

    #[test]
    fn mark_of_a_vanished_file_is_dropped_on_rebuild() {
        let mut pane = Pane::new(PathBuf::from("/tmp"));
        pane.set_entries(vec![
            FileEntry::new(PathBuf::from("/tmp/a.txt"), EntryKind::File, 1, None, None),
            FileEntry::new(PathBuf::from("/tmp/b.txt"), EntryKind::File, 2, None, None),
        ]);
        pane.mark_all();
        assert_eq!(pane.marked_count(), 2);

        // Файл удалили и каталог перечитали: призрачная отметка не должна попасть в операцию.
        pane.set_entries(vec![FileEntry::new(
            PathBuf::from("/tmp/a.txt"),
            EntryKind::File,
            1,
            None,
            None,
        )]);
        assert_eq!(pane.marked_count(), 1);
        assert!(pane.is_marked(Path::new("/tmp/a.txt")));
        assert!(!pane.is_marked(Path::new("/tmp/b.txt")));
    }

    #[test]
    fn invert_touches_only_visible_rows() {
        let mut pane = Pane::new(PathBuf::from("/tmp"));
        pane.set_entries(vec![
            FileEntry::new(PathBuf::from("/tmp/a.txt"), EntryKind::File, 1, None, None),
            FileEntry::new(PathBuf::from("/tmp/b.txt"), EntryKind::File, 1, None, None),
            FileEntry::new(PathBuf::from("/tmp/c.log"), EntryKind::File, 1, None, None),
        ]);
        pane.set_filter("txt".to_string());
        pane.mark_all();
        assert_eq!(pane.marked_count(), 2);
        pane.invert_marks();
        assert_eq!(
            pane.marked_count(),
            0,
            "инверсия видимого сняла видимые, а .log не задела"
        );
    }

    #[test]
    fn history_goes_back_forward_and_drops_the_future() {
        let mut pane = Pane::new(PathBuf::from("/tmp"));
        pane.navigate_to(PathBuf::from("/tmp/a"));
        pane.navigate_to(PathBuf::from("/tmp/a/b"));
        assert_eq!(pane.history_back(), Some(PathBuf::from("/tmp/a")));
        assert_eq!(pane.history_back(), Some(PathBuf::from("/tmp")));
        assert_eq!(pane.history_back(), None, "дальше назад идти некуда");
        assert_eq!(pane.history_forward(), Some(PathBuf::from("/tmp/a")));

        pane.navigate_to(PathBuf::from("/tmp/c"));
        assert_eq!(
            pane.history_forward(),
            None,
            "новая ветка отбрасывает «вперёд»"
        );
        assert_eq!(
            pane.history(),
            &[
                PathBuf::from("/tmp"),
                PathBuf::from("/tmp/a"),
                PathBuf::from("/tmp/c")
            ]
        );
    }

    #[test]
    fn history_is_bounded() {
        let mut pane = Pane::new(PathBuf::from("/tmp/0"));
        for step in 1..600 {
            pane.navigate_to(PathBuf::from(format!("/tmp/{step}")));
        }
        assert_eq!(pane.history().len(), 512, "история не растёт без предела");
        assert_eq!(pane.history().last(), Some(&PathBuf::from("/tmp/599")));
        assert_eq!(pane.history_index(), 511);
    }

    #[test]
    fn cursor_does_not_leave_the_list() {
        let mut pane = pane();
        pane.move_cursor(-5);
        assert_eq!(pane.cursor(), 0);
        pane.move_cursor(99);
        assert_eq!(pane.cursor(), pane.rows().len() - 1);
    }

    #[test]
    fn the_same_path_marks_only_the_cursor_directory() {
        // «Выделить все файлы с этим путём»: в ветке строки из разных каталогов
        // стоят рядом, и команда отмечает только файлы каталога курсора.
        let mut pane = Pane::new(PathBuf::from("/tmp"));
        pane.set_entries(vec![
            FileEntry::new(
                PathBuf::from("/tmp/one.txt"),
                EntryKind::File,
                0,
                None,
                None,
            ),
            FileEntry::new(
                PathBuf::from("/tmp/two.txt"),
                EntryKind::File,
                0,
                None,
                None,
            ),
            FileEntry::new(
                PathBuf::from("/tmp/sub/three.txt"),
                EntryKind::File,
                0,
                None,
                None,
            ),
        ]);
        // Первая строка списка — `..`: курсор встаёт на первый файл.
        pane.set_cursor(1);
        assert_eq!(
            pane.mark_same_parent(),
            2,
            "два файла корня, вложенный не тронут"
        );
        assert_eq!(pane.marked_count(), 2);
        assert_eq!(pane.unmark_same_parent(), 2);
        assert_eq!(pane.marked_count(), 0);
    }

    #[test]
    fn the_range_of_marks_shrinks_when_the_cursor_goes_back() {
        // `Shift+↓` отмечает, `Shift+↑` сужает выбор и снимает своё же: раньше
        // диапазон только расширялся, и «обратное выделение» не работало.
        let mut pane = Pane::new(PathBuf::from("/tmp"));
        pane.set_entries(vec![
            entry("a.txt"),
            entry("b.txt"),
            entry("c.txt"),
            entry("d.txt"),
        ]);
        pane.set_cursor(1);
        pane.extend_marks(1);
        pane.extend_marks(1);
        assert_eq!(pane.marked_count(), 3, "a, b, c отмечены");
        pane.extend_marks(-1);
        assert_eq!(pane.marked_count(), 2, "вернулись — c снят");
        pane.extend_marks(-1);
        assert_eq!(pane.marked_count(), 0, "и a снята обратно: на якоре — снимок (пустой)");
        pane.extend_marks(1);
        assert_eq!(pane.marked_count(), 2, "снова вниз — b вернулся");
    }

    #[test]
    fn a_range_survives_a_marked_row_it_passes_over() {
        // Строка, отмеченная до диапазона, остаётся отмеченной и после сужения:
        // снимок хранит её, а не «всё, что было в диапазоне».
        let mut pane = Pane::new(PathBuf::from("/tmp"));
        pane.set_entries(vec![entry("a.txt"), entry("b.txt"), entry("c.txt")]);
        pane.set_cursor(1);
        pane.toggle_mark_at_cursor();
        pane.mark_anchor = Some(1);
        pane.range_base = None;
        pane.extend_marks(1);
        assert_eq!(pane.marked_count(), 2, "a (Insert) и b (диапазон)");
        pane.extend_marks(-1);
        assert_eq!(pane.marked_count(), 1, "b снят, a остался");
        assert!(pane.is_marked(Path::new("/tmp/a.txt")));
    }
    #[test]
    fn ordinary_movement_ends_the_range() {
        // Диапазон живёт до первого обычного шага курсора. Проверка различительная:
        // старый якорь остаётся на строке 4, курсор уходит на строку 1 — если
        // якорь не сброшен, `Shift+↓` отметит строки 2…4 и не тронет первую.
        let mut pane = Pane::new(PathBuf::from("/tmp"));
        pane.set_entries(vec![
            entry("a.txt"),
            entry("b.txt"),
            entry("c.txt"),
            entry("d.txt"),
        ]);
        // Строка 0 — `..`, файлы со строки 1.
        pane.set_cursor(3);
        pane.extend_marks(1);
        assert!(
            pane.is_marked_row(3) && pane.is_marked_row(4),
            "первый диапазон"
        );
        pane.move_cursor(-3);
        assert_eq!(pane.cursor(), 1);
        assert_eq!(pane.mark_anchor(), None, "якорь снят обычным движением");
        pane.extend_marks(1);
        assert!(
            pane.is_marked_row(1),
            "новый диапазон идёт от строки 1, а не от старого якоря на строке 4"
        );
        assert!(pane.is_marked_row(2), "и следующая строка тоже");
    }

    #[test]
    fn mass_operations_drop_the_range_snapshot() {
        // После массовой операции `Shift+↓` не возвращает старый снимок: иначе
        // «снять всё» отменялось бы одной стрелкой, а «инвертировать» — путалось
        // бы с прежним диапазоном.
        let setup = || {
            let mut pane = Pane::new(PathBuf::from("/tmp"));
            pane.set_entries(vec![
                entry("a.txt"),
                entry("b.txt"),
                entry("c.txt"),
                entry("d.txt"),
            ]);
            pane.set_cursor(2);
            pane.extend_marks(1);
            assert_eq!(pane.marked_count(), 2, "диапазон 2…3");
            pane
        };

        let mut cleared = setup();
        cleared.clear_marks();
        cleared.extend_marks(1);
        assert_eq!(
            cleared.marked_count(),
            2,
            "новый диапазон 3…4, а не старый 2…3"
        );

        let mut all = setup();
        all.mark_all();
        all.extend_marks(1);
        assert_eq!(
            all.marked_count(),
            4,
            "отмечено всё видимое, и снимок не мешает"
        );

        let mut inverted = setup();
        inverted.invert_marks();
        inverted.extend_marks(1);
        assert!(
            inverted.is_marked_row(1),
            "строка 1 отмечена инверсией и не снята старым снимком"
        );
    }

    #[test]
    fn marked_directory_roots_are_materialized_only_to_the_requested_limit() {
        let mut pane = Pane::new(PathBuf::from("/tmp"));
        pane.set_entries(vec![
            FileEntry::new("/tmp/a".into(), EntryKind::Dir, 0, None, None),
            FileEntry::new("/tmp/b".into(), EntryKind::Dir, 0, None, None),
            FileEntry::new("/tmp/c.txt".into(), EntryKind::File, 1, None, None),
        ]);
        for name in ["a", "b", "c.txt"] {
            pane.toggle_mark_path(&PathBuf::from("/tmp").join(name));
        }
        let (roots, omitted) = pane.marked_directories_limited(1);
        assert_eq!(roots, vec![PathBuf::from("/tmp/a")]);
        assert_eq!(omitted, 1, "marked files are not roots");
    }

    #[test]
    fn going_back_to_the_parent_row_leaves_nothing_marked() {
        // `Shift+↓` от `..` и обратно: `..` не отмечается, и на возврате не
        // остаётся отмеченной первая же строка.
        let mut pane = Pane::new(PathBuf::from("/tmp"));
        pane.set_entries(vec![entry("a.txt"), entry("b.txt"), entry("c.txt")]);
        // Строка 0 — `..`: её ставит сам `Pane` при сборке строк.
        assert_eq!(pane.rows()[0].kind(), EntryKind::Parent);
        pane.set_cursor(0);
        pane.extend_marks(1);
        assert!(pane.is_marked_row(1), "строка под курсором отмечена");
        assert!(!pane.is_marked_row(0), "`..` не отмечается");
        pane.extend_marks(-1);
        assert_eq!(pane.cursor(), 0, "вернулись на `..`");
        assert_eq!(pane.marked_count(), 0, "ничего не осталось отмеченным");
    }

    #[test]
    fn shift_click_extends_and_shrinks_range_from_anchor() {
        let mut pane = Pane::new(PathBuf::from("/tmp"));
        pane.set_entries(vec![
            entry("a.txt"),
            entry("b.txt"),
            entry("c.txt"),
            entry("d.txt"),
        ]);
        pane.set_cursor(1);
        pane.extend_marks_to(3);
        assert_eq!(pane.cursor(), 3);
        assert_eq!(pane.marked_count(), 3, "отмечены 1..=3");
        pane.extend_marks_to(2);
        assert_eq!(pane.marked_count(), 2, "диапазон сузился до 1..=2");
        assert!(!pane.is_marked_row(3));
    }

    #[test]
    fn unmarking_clears_range_anchor() {
        let mut pane = Pane::new(PathBuf::from("/tmp"));
        pane.set_entries(vec![entry("a.txt"), entry("b.txt"), entry("c.txt")]);
        pane.set_cursor(1);
        assert!(pane.toggle_mark_at_cursor(), "отметили a.txt");
        assert!(!pane.toggle_mark_at_cursor(), "сняли отметку с a.txt");
        assert_eq!(pane.mark_anchor(), None, "снятие отметки сбрасывает якорь");
    }

    // Замеры вместо памяти

    /// Бюджет «первого экрана» на каталоге в 100 000 имён: сортировка, фильтр и построение списка
    /// Строк. Число — факт замера плюс половина (порог по факту, иначе тест
    /// краснеет на чужом железе и его отключают).
    const FIRST_SCREEN_BUDGET: std::time::Duration = std::time::Duration::from_millis(50);

    /// Медиана из пяти прогонов: одно число — это скорость случайного кадра, а не стоимость пути.
    fn median_of_five(mut runs: Vec<std::time::Duration>) -> std::time::Duration {
        runs.sort();
        runs[runs.len() / 2]
    }

    #[test]
    #[ignore = "замер: cargo test --release -p tn-core -- --ignored --nocapture"]
    fn the_first_screen_of_a_hundred_thousand_names_stays_within_its_budget() {
        // Что мерим: путь «прочитали каталог → человек видит строки». Это то, что выглядит как
        // «зависло»: бюджет в коде есть (первые партии скана), проверки не было.
        let names: Vec<FileEntry> = (0..100_000)
            .map(|number| entry(&format!("file-{number:06}.txt")))
            .collect();
        let mut runs = Vec::with_capacity(5);
        for _ in 0..5 {
            // Клон готовится **вне** замера: мерим построение строк, а не копирование входа.
            let batch = names.clone();
            let mut pane = Pane::new(PathBuf::from("/tmp"));
            let start = std::time::Instant::now();
            pane.set_entries(batch);
            let spent = start.elapsed();
            // Строка `..` — тоже строка списка: сравниваем не «ровно 100 000», а «не меньше».
            assert!(pane.rows().len() >= 100_000, "строки построены");
            runs.push(spent);
        }
        let fact = median_of_five(runs);
        // Число печатается всегда: замер без названного числа — дневник, а не отчёт.
        println!("первая выдача на 100 000 имён: {fact:?}, бюджет {FIRST_SCREEN_BUDGET:?}");
        assert!(
            fact <= FIRST_SCREEN_BUDGET,
            "первая выдача строк на 100 000 имён: {fact:?}, бюджет {FIRST_SCREEN_BUDGET:?}"
        );
    }
}
