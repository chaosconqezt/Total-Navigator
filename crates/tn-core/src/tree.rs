//! Состояние дерева каталогов без дискового ввода-вывода.
//!
//! Shell загружает детей раскрытой ветви через `tn-fs`; это ядро хранит пути,
//! порядок и выбор, а UI получает только плоский видимый preorder-список.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Node {
    children: Vec<PathBuf>,
    children_loaded: bool,
    expanded: bool,
}

impl Node {
    fn new() -> Self {
        Self {
            children: Vec::new(),
            children_loaded: false,
            expanded: false,
        }
    }
}

/// Одна видимая строка дерева. Пути остаются `PathBuf`: имена могут быть не UTF-8.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeRow {
    pub path: PathBuf,
    pub depth: usize,
    pub expanded: bool,
    /// Истина, пока ветка не прочитана или в ней уже есть дочерние каталоги.
    pub expandable: bool,
    pub current: bool,
    pub selected: bool,
}

/// Дерево одной вкладки. Начальная ветка — предки текущего каталога;
/// прочитанные соседи и раскрытые ветви сохраняются при навигации внутри корня.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectoryTree {
    root: PathBuf,
    current: PathBuf,
    selected: PathBuf,
    nodes: BTreeMap<PathBuf, Node>,
}

impl DirectoryTree {
    /// Создать дерево с раскрытым путём от корня файловой системы до `current`.
    pub fn new(current: impl Into<PathBuf>) -> Self {
        let current = current.into();
        let chain = path_chain(&current);
        let root = chain.first().cloned().unwrap_or_else(|| current.clone());
        let mut tree = Self {
            root,
            current: current.clone(),
            selected: current,
            nodes: BTreeMap::new(),
        };
        tree.ensure_chain(&chain);
        tree
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn current(&self) -> &Path {
        &self.current
    }

    pub fn selected(&self) -> &Path {
        &self.selected
    }

    /// Изменение каталога панели раскрывает его предков и ставит выбор на него.
    /// Если путь перешёл на другой том/корень, кэш старого дерева сбрасывается.
    pub fn sync_current(&mut self, current: impl Into<PathBuf>) {
        let current = current.into();
        let chain = path_chain(&current);
        let new_root = chain.first().cloned().unwrap_or_else(|| current.clone());
        if new_root != self.root {
            self.root = new_root;
            self.nodes.clear();
        }
        self.ensure_chain(&chain);
        self.current = current.clone();
        self.selected = current;
    }

    /// Сколько видимых строк сейчас; удобно для двери перемещения курсора.
    pub fn visible_rows(&self) -> Vec<TreeRow> {
        let mut rows = Vec::new();
        self.append_visible(&self.root, 0, &mut rows);
        rows
    }

    /// Индекс выбранной строки и всего видимых строк одним обходом, без
    /// материализации списка: статус спрашивает именно эти числа, а весь
    /// плоский список на каждый кадр строить не нужно.
    pub fn selected_and_visible_count(&self) -> (Option<usize>, usize) {
        fn walk(
            tree: &DirectoryTree,
            path: &Path,
            index: &mut usize,
            selected: &mut Option<usize>,
        ) {
            let Some(node) = tree.nodes.get(path) else {
                return;
            };
            if path == tree.selected {
                *selected = Some(*index);
            }
            *index += 1;
            if node.expanded {
                for child in &node.children {
                    walk(tree, child, index, selected);
                }
            }
        }
        let (mut index, mut selected) = (0usize, None);
        walk(self, &self.root, &mut index, &mut selected);
        (selected, index)
    }

    /// Видимые строки `[start, start + limit)` без материализации всего
    /// списка: обход идёт по дереву, а строки собираются только из окна —
    /// экран показывает часть строк, а не всё раскрытое дерево.
    pub fn visible_rows_window(&self, start: usize, limit: usize) -> Vec<TreeRow> {
        fn collect(
            tree: &DirectoryTree,
            path: &Path,
            depth: usize,
            index: &mut usize,
            start: usize,
            limit: usize,
            rows: &mut Vec<TreeRow>,
        ) {
            let Some(node) = tree.nodes.get(path) else {
                return;
            };
            let here = *index;
            *index += 1;
            if here >= start && here < start + limit {
                rows.push(TreeRow {
                    path: path.to_path_buf(),
                    depth,
                    expanded: node.expanded,
                    expandable: !node.children_loaded || !node.children.is_empty(),
                    current: path == tree.current,
                    selected: path == tree.selected,
                });
            }
            if here >= start + limit {
                return;
            }
            if node.expanded {
                for child in &node.children {
                    collect(tree, child, depth + 1, index, start, limit, rows);
                }
            }
        }
        let mut rows = Vec::new();
        let mut index = 0usize;
        collect(self, &self.root, 0, &mut index, start, limit, &mut rows);
        rows
    }

    /// Установить курсор на видимый узел. Скрытую свёрнутую ветку выбрать нельзя.
    pub fn select(&mut self, path: &Path) -> bool {
        if !self.visible_rows().iter().any(|row| row.path == path) {
            return false;
        }
        self.selected = path.to_path_buf();
        true
    }

    /// Передвинуть курсор по видимым строкам; границы зажимаются.
    pub fn move_selection(&mut self, delta: isize) -> bool {
        let rows = self.visible_rows();
        let Some(index) = rows.iter().position(|row| row.path == self.selected) else {
            return false;
        };
        if rows.is_empty() {
            return false;
        }
        let next = index.saturating_add_signed(delta).min(rows.len() - 1);
        self.selected = rows[next].path.clone();
        next != index
    }

    /// Раскрыть/свернуть узел. Возвращает `true`, когда его детей ещё надо загрузить.
    pub fn toggle_expanded(&mut self, path: &Path) -> Option<bool> {
        let node = self.nodes.get_mut(path)?;
        if node.expanded {
            node.expanded = false;
            if self.selected != path && self.selected.starts_with(path) {
                self.selected = path.to_path_buf();
            }
            Some(false)
        } else {
            node.expanded = true;
            Some(!node.children_loaded)
        }
    }

    /// Пути раскрытых, ещё не прочитанных папок. Shell ставит их в `tn-fs`.
    pub fn pending_expansions(&self) -> Vec<PathBuf> {
        self.nodes
            .iter()
            .filter(|(_, node)| node.expanded && !node.children_loaded)
            .map(|(path, _)| path.clone())
            .collect()
    }

    /// Применить готовые дочерние каталоги одной папки. Не-прямые пути игнорируются.
    /// Возвращает `false`, если родитель уже не принадлежит этому дереву.
    pub fn set_children(&mut self, parent: &Path, mut children: Vec<PathBuf>) -> bool {
        if !self.nodes.contains_key(parent) {
            return false;
        }
        children.retain(|child| child.parent() == Some(parent));
        children.sort();
        children.dedup();

        // Текущий путь обязан оставаться проходимым даже если каталог успели удалить
        // между сканом панели и загрузкой ветви: выбор не должен исчезать из дерева.
        let chain = path_chain(&self.current);
        if let Some(index) = chain.iter().position(|path| path == parent)
            && let Some(on_path) = chain.get(index + 1)
            && !children.contains(on_path)
        {
            children.push(on_path.clone());
            children.sort();
        }

        let node_paths = children.clone();
        if let Some(node) = self.nodes.get_mut(parent) {
            node.children = children;
            node.children_loaded = true;
        }
        for child in node_paths {
            self.nodes.entry(child).or_insert_with(Node::new);
        }
        true
    }

    pub fn children_loaded(&self, path: &Path) -> Option<bool> {
        self.nodes.get(path).map(|node| node.children_loaded)
    }

    fn ensure_chain(&mut self, chain: &[PathBuf]) {
        for path in chain {
            self.nodes.entry(path.clone()).or_insert_with(Node::new);
        }
        for pair in chain.windows(2) {
            let (parent, child) = (&pair[0], &pair[1]);
            if let Some(node) = self.nodes.get_mut(parent) {
                if !node.children.contains(child) {
                    node.children.push(child.clone());
                    node.children.sort();
                }
                node.expanded = true;
            }
        }
    }

    fn append_visible(&self, path: &Path, depth: usize, rows: &mut Vec<TreeRow>) {
        let Some(node) = self.nodes.get(path) else {
            return;
        };
        rows.push(TreeRow {
            path: path.to_path_buf(),
            depth,
            expanded: node.expanded,
            expandable: !node.children_loaded || !node.children.is_empty(),
            current: path == self.current,
            selected: path == self.selected,
        });
        if node.expanded {
            for child in &node.children {
                self.append_visible(child, depth + 1, rows);
            }
        }
    }
}

fn path_chain(path: &Path) -> Vec<PathBuf> {
    let mut chain: Vec<PathBuf> = path
        .ancestors()
        .filter(|ancestor| !ancestor.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .collect();
    chain.reverse();
    if chain.is_empty() {
        chain.push(path.to_path_buf());
    }
    chain
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_path_opens_with_ancestors_expanded_and_cursor_on_current() {
        let tree = DirectoryTree::new("/work/project/src");
        let rows = tree.visible_rows();
        assert_eq!(
            rows.iter().map(|row| row.path.as_path()).collect::<Vec<_>>(),
            [Path::new("/"), Path::new("/work"), Path::new("/work/project"), Path::new("/work/project/src")]
        );
        assert!(rows[..3].iter().all(|row| row.expanded));
        assert!(rows.last().is_some_and(|row| row.current && row.selected));
        assert_eq!(rows.iter().map(|row| row.depth).collect::<Vec<_>>(), [0, 1, 2, 3]);
    }

    #[test]
    fn child_scan_is_direct_only_and_visible_after_expand() {
        let mut tree = DirectoryTree::new("/work/project");
        assert_eq!(tree.pending_expansions(), [PathBuf::from("/"), PathBuf::from("/work")]);
        assert!(tree.set_children(
            Path::new("/work/project"),
            vec![
                PathBuf::from("/work/project/z"),
                PathBuf::from("/work/project/a"),
                PathBuf::from("/work/project/a/nested"),
            ],
        ));
        let row = tree.visible_rows().into_iter().find(|row| row.path == Path::new("/work/project")).unwrap();
        assert!(row.expandable);
        assert_eq!(tree.toggle_expanded(Path::new("/work/project")), Some(false));
        let visible = tree.visible_rows();
        let names = visible.iter().filter(|row| row.depth == 3).map(|row| row.path.file_name()).collect::<Vec<_>>();
        assert_eq!(names, [Some(std::ffi::OsStr::new("a")), Some(std::ffi::OsStr::new("z"))]);
        assert_eq!(tree.toggle_expanded(Path::new("/work/project")), Some(false));
        let visible = tree.visible_rows();
        assert_eq!(visible.last().map(|row| row.path.as_path()), Some(Path::new("/work/project")));
        assert!(tree.toggle_expanded(Path::new("/work/project/a")).is_some());
        assert!(!tree.set_children(Path::new("/missing"), vec![]));
    }

    #[test]
    fn changing_directory_keeps_loaded_siblings_and_reveals_new_path() {
        let mut tree = DirectoryTree::new("/work/project/src");
        tree.set_children(Path::new("/work/project"), vec![PathBuf::from("/work/project/src"), PathBuf::from("/work/project/tests")]);
        tree.sync_current("/work/project/tests/unit");
        let rows = tree.visible_rows();
        assert!(rows.iter().any(|row| row.path == Path::new("/work/project/src")));
        assert!(rows.iter().any(|row| row.path == Path::new("/work/project/tests/unit") && row.current && row.selected));
    }

    #[test]
    fn counting_and_window_agree_with_the_flattened_list() {
        let mut tree = DirectoryTree::new("/work/project");
        assert!(tree.set_children(
            Path::new("/work/project"),
            vec![
                PathBuf::from("/work/project/a"),
                PathBuf::from("/work/project/z"),
                PathBuf::from("/work/project/a/nested"),
            ],
        ));
        assert!(tree.toggle_expanded(Path::new("/work/project")).is_some());
        assert!(tree.select(Path::new("/work/project/z")));

        let rows = tree.visible_rows();
        let (selected, total) = tree.selected_and_visible_count();
        assert_eq!(total, rows.len(), "счётчик равен полному списку");
        assert_eq!(
            selected,
            rows.iter().position(|row| row.selected),
            "индекс выбранной строки тот же"
        );
        assert_eq!(
            tree.visible_rows_window(1, 3),
            rows[1..4].to_vec(),
            "окно совпадает со срезом полного списка"
        );
        assert!(tree.visible_rows_window(0, 0).is_empty());
        assert!(tree.visible_rows_window(rows.len(), 5).is_empty());
    }

    #[test]
    fn collapsing_a_branch_hides_descendants_and_restores_selection_to_parent() {
        let mut tree = DirectoryTree::new("/work/project/src");
        tree.set_children(Path::new("/work/project"), vec![PathBuf::from("/work/project/src"), PathBuf::from("/work/project/tests")]);
        assert!(tree.select(Path::new("/work/project/tests")));
        assert_eq!(tree.toggle_expanded(Path::new("/work/project")), Some(false));
        assert_eq!(tree.selected(), Path::new("/work/project"));
        assert!(!tree.visible_rows().iter().any(|row| row.path == Path::new("/work/project/tests")));
    }
}
