//! FM-61: реальная корзина в отдельном процессе с изолированным XDG_DATA_HOME.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[cfg(target_os = "linux")]
#[test]
fn verified_duplicate_goes_to_isolated_trash() {
    use std::fs;
    use std::path::Path;
    use std::process::Command;
    use tn_fs::dupes::{self, Confirm, HashCache};
    use tn_fs::dupes_verify::RemovalPlan;
    use tn_fs::ops::{CancelToken, OpState};

    const ENV: &str = "TN_DUPE_TRASH_TEST_DIR";
    if let Some(root) = std::env::var_os(ENV) {
        let root = Path::new(&root);
        let a = root.join("selected");
        let b = root.join("keeper");
        fs::write(&a, b"same bytes").unwrap();
        fs::write(&b, b"same bytes").unwrap();
        let token = CancelToken::new();
        let report = dupes::find(&[a.clone(), b.clone()], &token, &mut HashCache::new(), Confirm::Bytes);
        let plan = RemovalPlan::new(&report, std::slice::from_ref(&a)).unwrap();
        let competing = RemovalPlan::new(&report, std::slice::from_ref(&b)).unwrap();
        let done = plan.execute(&token).unwrap();
        assert_eq!(done.state(), OpState::Done);
        assert_eq!(done.removed, vec![a.clone()]);
        assert!(!a.exists());
        assert_eq!(fs::read(&b).unwrap(), b"same bytes");
        assert!(tn_fs::trashcan::list().unwrap().iter().any(|item| item.original == a));
        assert!(competing.execute(&token).is_err(), "повторная задача не удаляет последнюю копию");
        assert_eq!(fs::read(&b).unwrap(), b"same bytes");
        return;
    }
    let root = std::env::temp_dir().join(format!("tn-dupe-trash-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("data")).unwrap();
    fs::create_dir_all(root.join("home")).unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "verified_duplicate_goes_to_isolated_trash", "--nocapture", "--test-threads=1"])
        .env(ENV, &root)
        .env("HOME", root.join("home"))
        .env("XDG_DATA_HOME", root.join("data"))
        .status().unwrap();
    let _ = fs::remove_dir_all(&root);
    assert!(status.success(), "сценарий в отдельном процессе не прошёл");
}
