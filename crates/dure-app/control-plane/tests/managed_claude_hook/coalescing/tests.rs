use crate::source::managed_claude_hook::coalescing::Stamp;
use std::fs;

#[test]
fn only_successful_same_generation_reports_coalesce() {
    let root = tempfile::tempdir().unwrap();
    let mut fence = super::super::session_fence(&super::super::tests::environment()).unwrap();
    let stamp = Stamp::new(root.path(), "../conversation", &fence);
    assert!(!stamp.recent());
    stamp.record();
    assert!(stamp.recent());
    fence.terminal_epoch = "next-generation".into();
    let changed = Stamp::new(root.path(), "../conversation", &fence);
    assert!(!changed.recent());
    changed.record();
    assert!(changed.recent());
    assert!(!stamp.recent());
    assert_eq!(
        fs::read_dir(root.path().join("hook-throttle"))
            .unwrap()
            .count(),
        1
    );
}

#[test]
fn a_forgotten_stamp_coalesces_nothing() {
    let root = tempfile::tempdir().unwrap();
    let fence = super::super::session_fence(&super::super::tests::environment()).unwrap();
    let stamp = Stamp::new(root.path(), "conversation", &fence);
    stamp.forget();
    stamp.record();
    assert!(stamp.recent());
    stamp.forget();
    assert!(!stamp.recent());
}
