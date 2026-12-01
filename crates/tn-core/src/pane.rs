//! Панель: каталог, строки и курсор.
//!
//! Одна проекция (инвариант I2): `rows` — единственный список, который читают
//! рендер, клавиатура и операции. `entries` — то, что пришло из скана, и оно
//! наружу не отдаётся, чтобы никто не построил вторую копию.
//!
//! История принадлежит панели (вкладке), а не окну: у каждой вкладки свой путь
//! назад и вперёд, как в TC.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::entry::{EntryKind, FileEntry};
use crate::filter;
use crate::mask::MaskSet;
use crate::sort::{compare_entries, extension_of, SortKey, SortSpec};

/// Как панель показывает строки: пункты TC «Краткий» (`Ctrl+F1`) и «Подробный»
/// (`Ctrl+F2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewMode {
    /// Только имена: больше строк на экране.
    Brief,
    /// Имена и размеры/время.
    Detailed,
}

impl ViewMode {
    pub fn id(self) -> &'static str {
        match self {
            Self::Brief => "brief",
            Self::Detailed => "detailed",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Pane {
    location: PathBuf,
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
    /// «Показать только выделенные объекты»: список сужается до отмеченных.
    marked_only: bool,
    /// Пройденные каталоги; `history_index` — где мы сейчас. Вперёд от индекса
    /// всегда либо пусто, либо отбрасывается при новом переходе.
    history: Vec<PathBuf>,
    history_index: usize,
    /// Отметки живут по пути, а не по строке: сортировка и фильтр их не сдвигают.
    marks: HashSet<PathBuf>,
    /// Откуда тянется диапазон отметок (`Shift+↑/↓`): строка, где диапазон начался.
    /// Пока диапазон не начат, его началом считается курсор — как в TC.
    mark_anchor: Option<usize>,
    /// Отметки такими, какими они были до начала диапазона (`Shift+↑/↓`).
    ///
    /// Без этого снимка обратный ход диапазона не снимал бы отметки: в TC
    /// `Shift+↑` после `Shift+↓` сужает выбор, а не оставляет пройденное.
    range_base: Option<HashSet<PathBuf>>,
}

/// Больше 512 шагов назад никто не ходит, а память конечна.
const HISTORY_LIMIT: usize = 512;

impl Pane {
    pub fn new(location: PathBuf) -> Self {
        Self {
            excludes: Vec::new(),
            history: vec![location.clone()],
            location,
            entries: Vec::new(),
            rows: Vec::new(),
            cursor: 0,
            scroll: 0,
            filter: String::new(),
            sort: SortSpec::default(),
            show_hidden: false,
            view: ViewMode::Detailed,
            marked_only: false,
            history_index: 0,
            marks: HashSet::new(),
            mark_anchor: None,
            range_base: None,
        }
    }

    pub fn location(&self) -> &Path {
        &self.location
    }

    /// Новый каталог без записи в историю: строки и курсор начинаются с чистого листа.
    /// Так показываются шаг назад/вперёд и перечитывание — индекс истории уже сдвинут.
    pub fn reset_location(&mut self, location: PathBuf) {
        self.location = location;
        self.entries.clear();
        self.rows.clear();
        self.cursor = 0;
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
        self.entries = entries;
        self.rebuild(true);
    }

    /// Only a completed scan can prove that a marked path disappeared.
    pub fn prune_missing_marks(&mut self) {
        // Отметка исчезнувшего файла — призрак: он попал бы в операцию и упал бы там.
        // Чистим только при замене данных: сортировка и фильтр состав файлов не меняют.
        let alive: HashSet<PathBuf> = self
            .entries
            .iter()
            .map(|entry| entry.path().to_path_buf())
            .collect();
        self.marks.retain(|path| alive.contains(path));
        self.rebuild(true);
    }

    /// Дописать партию прочитанного, не теряя места пользователя.
    ///
    /// Так выглядит двухфазная выдача: первая партия — экран, следующие
    /// приходят по мере обхода. Курсор и прокрутка принадлежат пути, поэтому
    /// после пересортировки они возвращаются на тот же файл, а не на ту же
    /// строку (I22).
    pub fn append_entries(&mut self, entries: Vec<FileEntry>) {
        if entries.is_empty() {
            return;
        }
        let cursor_path = self.rows.get(self.cursor).map(|entry| entry.path().to_path_buf());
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

    /// Прокрутка колесом (правило TC): окно едет, курсор остаётся на своём файле,
    /// пока тот виден, и подтягивается за окном, когда иначе уехал бы с экрана.
    pub fn scroll_by(&mut self, delta: isize, visible: usize) {
        let rows = self.rows.len();
        if rows == 0 {
            self.scroll = 0;
            return;
        }
        let visible = visible.max(1).min(rows);
        let last_top = rows - visible;
        let top = (self.scroll as isize + delta).clamp(0, last_top as isize) as usize;
        self.scroll = top;
        if self.cursor < top {
            self.cursor = top;
        } else if self.cursor >= top + visible {
            self.cursor = top + visible - 1;
        }
    }

    /// Привести окно в порядок: курсор виден, окно не выходит за список.
    pub fn ensure_visible(&mut self, visible: usize) {
        let rows = self.rows.len();
        if rows == 0 {
            self.scroll = 0;
            return;
        }
        let visible = visible.max(1).min(rows);
        if self.cursor < self.scroll {
            self.scroll = self.cursor;
        } else if self.cursor >= self.scroll + visible {
            self.scroll = self.cursor + 1 - visible;
        }
        let last_top = rows - visible;
        self.scroll = self.scroll.min(last_top);
    }

    /// Курсор двигается в пределах строк и не выходит за них.
    pub fn move_cursor(&mut self, delta: isize) {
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
    }

    pub fn set_cursor_to_path(&mut self, path: &Path) {
        if let Some(index) = self.rows.iter().position(|entry| entry.path() == path) {
            self.cursor = index;
        }
    }

    pub fn sort(&self) -> SortSpec {
        self.sort
    }

    pub fn set_sort(&mut self, sort: SortSpec) {
        self.sort = sort;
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
        self.rebuild(true);
    }

    /// Режим вида панели (пункты TC «Краткий» / «Подробный»).
    pub fn view(&self) -> ViewMode {
        self.view
    }

    pub fn set_view(&mut self, view: ViewMode) {
        self.view = view;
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

    // ---- Отметки -------------------------------------------------------

    /// Отметить/снять строку под курсором. `..` отметить нельзя: это переход, а не файл.
    /// Где начался диапазон отметок. `None` — диапазона нет.
    pub fn mark_anchor(&self) -> Option<usize> {
        self.mark_anchor
    }

    /// Отметить диапазон от прежней отметки (или курсора) до новой строки и
    /// сдвинуть курсор.
    ///
    /// Диапазон считается от **снимка** отметок на момент его начала: обратный
    /// ход (`Shift+↑` после `Shift+↓`) сужает выбор, а не оставляет пройденное,
    /// и снимает то, что поставил сам. Это поведение TC, и раньше его не было.
    pub fn extend_marks(&mut self, delta: isize) -> usize {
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
        self.move_cursor(delta);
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
            if entry.kind() == EntryKind::Parent {
                continue;
            }
            self.marks.insert(entry.path().to_path_buf());
        }
        self.mark_anchor = Some(anchor);
        // Для `state` и тестов: сколько строк отмечено диапазоном.
        high.saturating_sub(low)
    }

    pub fn toggle_mark_at_cursor(&mut self) -> bool {
        let Some(path) = self.rows.get(self.cursor).map(|entry| {
            (entry.kind(), entry.path().to_path_buf())
        }) else {
            return false;
        };
        if path.0 == EntryKind::Parent {
            return false;
        }
        // Отметка `Insert` — тоже начало диапазона: следующий `Shift+↓`
        // продолжит выбор отсюда, а не от курсора после сдвига.
        self.mark_anchor = Some(self.cursor);
        // Insert начинает новый диапазон: его снимок — текущее состояние.
        self.range_base = None;
        self.toggle_mark_path(&path.1)
    }

    pub fn toggle_mark_path(&mut self, path: &Path) -> bool {
        let path = path.to_path_buf();
        if self.marks.contains(&path) {
            self.marks.remove(&path);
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
        } else {
            self.marks.remove(&path);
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

    /// Маска применяется к тому, что видно: скрытые и отфильтрованные строки не задеваются.
    pub fn mark_mask(&mut self, mask: &str) -> usize {
        let set = MaskSet::parse(mask);
        let mut count = 0;
        for entry in &self.rows {
            if entry.kind() != EntryKind::Parent
                && set.matches(entry.display())
                && self.marks.insert(entry.path().to_path_buf())
            {
                count += 1;
            }
        }
        count
    }

    pub fn unmark_mask(&mut self, mask: &str) -> usize {
        let set = MaskSet::parse(mask);
        let mut count = 0;
        for entry in &self.rows {
            if set.matches(entry.display()) && self.marks.remove(entry.path()) {
                count += 1;
            }
        }
        count
    }

    /// Отметить всё видимое.
    pub fn mark_all(&mut self) -> usize {
        self.mark_anchor = None;
        let mut count = 0;
        for entry in &self.rows {
            if entry.kind() != EntryKind::Parent
                && self.marks.insert(entry.path().to_path_buf())
            {
                count += 1;
            }
        }
        count
    }

    pub fn clear_marks(&mut self) -> usize {
        self.mark_anchor = None;
        let count = self.marks.len();
        self.marks.clear();
        count
    }

    /// Инвертировать видимое: скрытое остаётся как было — его не видно, значит не считается.
    pub fn invert_marks(&mut self) -> usize {
        self.mark_anchor = None;
        let mut count = 0;
        let paths: Vec<PathBuf> = self
            .rows
            .iter()
            .filter(|entry| entry.kind() != EntryKind::Parent)
            .map(|entry| entry.path().to_path_buf())
            .collect();
        for path in paths {
            if self.marks.remove(&path) {
                count += 1;
            } else {
                self.marks.insert(path);
                count += 1;
            }
        }
        count
    }

    /// Отметить всё с тем же расширением, что у строки под курсором (Alt+Num +).
    pub fn mark_same_extension_as_cursor(&mut self) -> usize {
        let Some(extension) = self
            .rows
            .get(self.cursor)
            .and_then(|entry| extension_of(entry.display()).map(str::to_lowercase))
        else {
            return 0;
        };
        let mut count = 0;
        for entry in &self.rows {
            if entry.kind() == EntryKind::Parent {
                continue;
            }
            let same = extension_of(entry.display())
                .map(str::to_lowercase)
                .as_deref()
                == Some(extension.as_str());
            if same && self.marks.insert(entry.path().to_path_buf()) {
                count += 1;
            }
        }
        count
    }

    pub fn unmark_same_extension_as_cursor(&mut self) -> usize {
        let Some(extension) = self
            .rows
            .get(self.cursor)
            .and_then(|entry| extension_of(entry.display()).map(str::to_lowercase))
        else {
            return 0;
        };
        let mut count = 0;
        for entry in &self.rows {
            let same = extension_of(entry.display())
                .map(str::to_lowercase)
                .as_deref()
                == Some(extension.as_str());
            if same && self.marks.remove(entry.path()) {
                count += 1;
            }
        }
        count
    }

    /// «Выделить всё (файлы/папки)»: всё, кроме `..`.
    pub fn mark_all_rows(&mut self) -> usize {
        let mut count = 0;
        for entry in &self.rows {
            if entry.kind() == EntryKind::Parent {
                continue;
            }
            if self.marks.insert(entry.path().to_path_buf()) {
                count += 1;
            }
        }
        count
    }

    /// «Выделить всё (файлы/папки)» — только файлы: каталоги не трогаем.
    pub fn mark_files(&mut self) -> usize {
        let mut count = 0;
        for entry in &self.rows {
            if entry.kind() != EntryKind::File {
                continue;
            }
            if self.marks.insert(entry.path().to_path_buf()) {
                count += 1;
            }
        }
        count
    }

    /// «Снять всё выделение (файлы/папки)» — только у файлов.
    pub fn unmark_files(&mut self) -> usize {
        let mut count = 0;
        for entry in &self.rows {
            if entry.kind() != EntryKind::File {
                continue;
            }
            if self.marks.remove(entry.path()) {
                count += 1;
            }
        }
        count
    }

    /// «Инвертировать выделение (файлы/папки)» — только у файлов.
    pub fn invert_files(&mut self) -> usize {
        let mut count = 0;
        for entry in &self.rows {
            if entry.kind() != EntryKind::File {
                continue;
            }
            let path = entry.path().to_path_buf();
            if self.marks.contains(&path) {
                self.marks.remove(&path);
            } else {
                self.marks.insert(path);
                count += 1;
            }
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
            let index = (self.cursor + len - step % len) % len;
            if self.marks.contains(self.rows[index].path()) {
                self.cursor = index;
                return Some(index);
            }
        }
        None
    }

    /// Отметки как список путей — «Сохранить выделение».
    pub fn mark_paths(&self) -> Vec<PathBuf> {
        self.marked().iter().map(|entry| entry.path().to_path_buf()).collect()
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

    /// Отметить файлы с тем же именем, что у курсора, но любым расширением
    /// («Выделить все файлы по имени» в меню TC).
    ///
    /// Каталоги не трогаем: пункт говорит «файлы», и папка `build` не должна
    /// отмечаться из-за файла `build.txt`.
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
            let changed = if mark {
                self.marks.insert(candidate.path().to_path_buf())
            } else {
                self.marks.remove(candidate.path())
            };
            if changed {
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

    /// «Выделить все файлы с этим путём» — файлы того же каталога, что и строка
    /// под курсором.
    ///
    /// Осмысленно в ветке (`Ctrl+B`): там строки из разных каталогов лежат
    /// рядом, и «этот путь» — единственный способ выбрать весь каталог. В
    /// обычном виде у всех строк путь один, поэтому команда отмечает всё — и
    /// это честно, а не пустой ход.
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
            let changed = if mark {
                self.marks.insert(candidate.path().to_path_buf())
            } else {
                self.marks.remove(candidate.path())
            };
            if changed {
                count += 1;
            }
        }
        count
    }

    /// Отмеченные — в порядке строк, а не в порядке салата из `HashSet`.
    pub fn marked(&self) -> Vec<&FileEntry> {
        self.rows
            .iter()
            .filter(|entry| {
                entry.kind() != EntryKind::Parent && self.marks.contains(entry.path())
            })
            .collect()
    }

    pub fn marked_count(&self) -> usize {
        self.rows
            .iter()
            .filter(|entry| {
                entry.kind() != EntryKind::Parent && self.marks.contains(entry.path())
            })
            .count()
    }

    /// Сводка панели для нижней полосы — как в первой версии
    /// (`fm-ui/views/status_bar.rs`) и как в TC: `0 Кб из 243 Кб, файлов: 0 из 5,
    /// папок: 0 из 4` — отмеченное «из» всего.
    ///
    /// Считается по видимым строкам: скрытое фильтром или `Ctrl+H` не участвует,
    /// иначе сумма спорила бы с тем, что видно на экране.
    pub fn summary(&self) -> String {
        let mut total_bytes = 0;
        let mut marked_bytes = 0;
        let mut files = 0;
        let mut marked_files = 0;
        let mut dirs = 0;
        let mut marked_dirs = 0;
        for entry in &self.rows {
            if entry.kind() == EntryKind::Parent {
                continue;
            }
            let marked = self.marks.contains(entry.path());
            if entry.is_dir() {
                dirs += 1;
                if marked {
                    marked_dirs += 1;
                }
                continue;
            }
            files += 1;
            total_bytes += entry.size();
            if marked {
                marked_files += 1;
                marked_bytes += entry.size();
            }
        }
        format!(
            "{} из {}, файлов: {} из {}, папок: {} из {}",
            size_label(marked_bytes),
            size_label(total_bytes),
            marked_files,
            files,
            marked_dirs,
            dirs
        )
    }

    /// Байты отмеченных файлов: каталоги в сумму не входят, их размер считается отдельно.
    pub fn marked_bytes(&self) -> u64 {
        self.rows
            .iter()
            .filter(|entry| {
                entry.kind() == EntryKind::File && self.marks.contains(entry.path())
            })
            .map(FileEntry::size)
            .sum()
    }

    /// Пересобрать проекцию. `keep_cursor` — сохранять позицию по пути.
    fn rebuild(&mut self, keep_cursor: bool) {
        let previous = if keep_cursor {
            self.rows.get(self.cursor).map(|entry| entry.path().to_path_buf())
        } else {
            None
        };
        let previous_index = self.cursor;

        let mut rows: Vec<FileEntry> = self
            .entries
            .iter()
            .filter(|entry| self.show_hidden || !entry.is_hidden())
            .filter(|entry| filter::matches(entry.display(), &self.filter))
            // Список исключений — тоже маска, поэтому проверка та же.
            .filter(|entry| {
                self.excludes.is_empty()
                    || !self
                        .excludes
                        .iter()
                        .any(|mask| filter::matches(entry.display(), mask))
            })
            .filter(|entry| !self.marked_only || self.marks.contains(entry.path()))
            .cloned()
            .collect();

        rows.sort_by(|a, b| compare_entries(a, b, &self.sort));
        rows.insert(0, FileEntry::parent_row(&self.location));


        self.rows = rows;

        let found = previous
            .and_then(|path| self.rows.iter().position(|entry| entry.path() == path));
        self.cursor = match found {
            Some(index) => index,
            None => previous_index.min(self.rows.len().saturating_sub(1)),
        };
        // Окно прокрутки не должно остаться за концом нового списка.
        self.scroll = self.scroll.min(self.rows.len().saturating_sub(1));
    }
}

/// Короткий размер для сводки панели: `243 Кб`, `1,2 Мб`, `512 Б`.
fn size_label(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    let value = bytes as f64;
    if bytes < 1024 {
        return format!("{bytes} Б");
    }
    if value < KIB * KIB {
        return format!("{:.0} Кб", value / KIB);
    }
    if value < KIB * KIB * KIB {
        return format!("{:.1} Мб", value / (KIB * KIB));
    }
    format!("{:.1} Гб", value / (KIB * KIB * KIB))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::EntryKind;

    fn entry(name: &str) -> FileEntry {
        FileEntry::new(PathBuf::from("/tmp").join(name), EntryKind::File, 0, None, None)
    }

    fn dir(name: &str) -> FileEntry {
        FileEntry::new(PathBuf::from("/tmp").join(name), EntryKind::Dir, 0, None, None)
    }

    fn pane() -> Pane {
        let mut pane = Pane::new(PathBuf::from("/tmp"));
        pane.set_entries(vec![entry("beta.txt"), dir("alpha"), entry("gamma.rs")]);
        pane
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
            FileEntry::new(PathBuf::from("/tmp/two.txt"), EntryKind::File, 1024, None, None),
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
        assert_eq!(pane.scroll(), 1, "в списке две строки — окно не дальше второй");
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
        pane.set_sort(SortSpec { key: SortKey::Size, ascending: false, ..SortSpec::default() });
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
        assert_eq!(pane.marked_count(), 0, "инверсия видимого сняла видимые, а .log не задела");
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
        assert_eq!(pane.history_forward(), None, "новая ветка отбрасывает «вперёд»");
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
        assert_eq!(pane.mark_same_parent(), 2, "два файла корня, вложенный не тронут");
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
        assert_eq!(pane.marked_count(), 1, "и b тоже");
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
}
