include!("../../src/private_record.rs");

mod tests {
    use super::*;

    #[test]
    fn creating_a_record_never_clobbers_the_winner_or_leaves_a_second_name() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("private");
        dure_private_files::create_private_directory(&folder).unwrap();
        let path = folder.join("record");
        assert!(create_bytes(&path, b"first").unwrap());
        let first = Entry::at(&path).unwrap();
        assert!(first.owner_only());
        assert!(!create_bytes(&path, b"second").unwrap());
        let kept = Entry::at(&path).unwrap();
        assert_eq!(kept.id(), first.id());
        assert_eq!(kept.links(), 1);
        assert_eq!(read(&path).unwrap().unwrap(), b"first");
        assert_eq!(fs::read_dir(folder).unwrap().count(), 1);
    }

    #[test]
    fn a_private_lock_reopens_the_same_file_and_refuses_a_second_name() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("private");
        dure_private_files::create_private_directory(&folder).unwrap();
        let lock = folder.join("lock");
        let first = open_private_lock(&lock).unwrap();
        let entry = Entry::of(&first).unwrap();
        assert!(entry.owner_only());
        let next = open_private_lock(&lock).unwrap();
        assert_eq!(entry.id(), Entry::of(&next).unwrap().id());
        fs::hard_link(&lock, root.path().join("alias")).unwrap();
        assert!(open_private_lock(&lock).is_err());
    }
}
