use super::*;

#[test]
fn alt_f10_loads_tree_and_navigation_stays_in_selected_pane() {
    let left = work_dir("tree-left");
    let current = left.join("current");
    let child = current.join("child");
    std::fs::create_dir_all(&child).expect("child directory");
    let right = work_dir("tree-right");

    let mut shell = Shell::with_scans(&current, &right, ScanPool::default()).expect("shell");
    shell.settle_scans();
    assert_eq!(shell.press("alt-f10"), Outcome::Done);
    shell.settle_scans();

    assert!(shell.pane(Side::Left).tree_mode());
    assert!(!shell.pane(Side::Right).tree_mode());
    let state: serde_json::Value = serde_json::from_str(&shell.state_json()).expect("state JSON");
    assert_eq!(state["left"]["tree"]["enabled"], true);
    assert_eq!(state["right"]["tree"]["enabled"], false);
    let rows = shell.pane(Side::Left).directory_tree().visible_rows();
    assert!(
        rows.iter()
            .any(|row| row.path == current && row.current && row.selected)
    );
    assert!(
        rows.windows(2)
            .all(|pair| pair[1].depth <= pair[0].depth + 1)
    );

    assert_eq!(shell.press("Right"), Outcome::Done);
    shell.settle_scans();
    assert!(
        shell
            .pane(Side::Left)
            .directory_tree()
            .visible_rows()
            .iter()
            .any(|row| row.path == child)
    );

    assert_eq!(shell.tree_select(Side::Left, &child), Outcome::Done);
    assert_eq!(shell.press("Enter"), Outcome::Done);
    assert_eq!(shell.pane(Side::Left).location(), child);
    assert_eq!(shell.pane(Side::Right).location(), right);
    assert!(shell.pane(Side::Left).tree_mode());
    assert!(!shell.pane(Side::Right).tree_mode());
    assert_eq!(shell.pane(Side::Left).directory_tree().selected(), child);
    assert_eq!(shell.press("Alt+F10"), Outcome::Done);
    assert!(!shell.pane(Side::Left).tree_mode());
    assert_eq!(shell.press("alt-f10"), Outcome::Done);
    assert!(shell.pane(Side::Left).tree_mode());
    assert!(!shell.pane(Side::Right).tree_mode());
}

#[test]
fn tree_scan_results_never_replace_the_file_list() {
    let root = work_dir("tree-keeps-list");
    std::fs::create_dir(root.join("folder")).expect("folder");
    std::fs::write(root.join("visible.txt"), b"file").expect("file");
    let mut shell = Shell::with_scans(&root, &root, ScanPool::default()).expect("shell");
    shell.settle_scans();
    assert!(
        shell
            .pane(Side::Left)
            .rows()
            .iter()
            .any(|entry| entry.path() == root.join("visible.txt"))
    );

    shell.toggle_directory_tree(Side::Left);
    shell.settle_scans();
    assert!(
        shell
            .pane(Side::Left)
            .rows()
            .iter()
            .any(|entry| entry.path() == root.join("visible.txt"))
    );
    assert_eq!(shell.tree_toggle_node(Side::Left, &root), Outcome::Done);
    shell.settle_scans();
    assert!(
        shell
            .pane(Side::Left)
            .directory_tree()
            .visible_rows()
            .iter()
            .any(|row| row.path == root.join("folder"))
    );
    let rendered = shell.render_pane(Side::Left, false);
    assert!(rendered.contains("folder"));
    assert!(
        !rendered.contains("visible.txt"),
        "дерево заменяет файловый список только в отображении"
    );
}

#[test]
fn the_tree_scrollbar_fraction_selects_the_middle_of_its_target_page() {
    let root = work_dir("tree-scroll-fraction");
    for index in 0..30 {
        std::fs::create_dir(root.join(format!("dir-{index:02}"))).expect("child directory");
    }
    let mut shell = Shell::with_scans(&root, &root, ScanPool::default()).expect("shell");
    shell.settle_scans();
    shell.toggle_directory_tree(Side::Left);
    shell.settle_scans();
    assert_eq!(shell.tree_toggle_node(Side::Left, &root), Outcome::Done);
    shell.settle_scans();
    shell.set_window_rows(8);

    assert_eq!(
        shell.panel_scroll_fraction_with_rows(Side::Left, 0.5, 4),
        Outcome::Done
    );
    let rows = shell.pane(Side::Left).directory_tree().visible_rows();
    let selected = rows
        .iter()
        .position(|row| row.selected)
        .expect("выбранный узел");
    let expected_first = tn_core::textwin::scroll_for_fraction(rows.len(), 4, 0.5).expect("доля");
    assert_eq!(
        selected.saturating_sub(2),
        expected_first,
        "видимое окно начинается в позиции ползунка"
    );
}
