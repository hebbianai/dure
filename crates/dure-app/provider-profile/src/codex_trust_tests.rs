use super::*;

const THEIRS: &str =
    "# mine\nmodel = 'gpt-5.6' # kept\n\n[projects.\"/theirs\"]\ntrust_level = \"trusted\"\n";

struct Config {
    _root: tempfile::TempDir,
    path: std::path::PathBuf,
    folder: String,
}

fn config(source: &str) -> Config {
    let root = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    let name = "a \"folder\"";
    #[cfg(windows)]
    let name = "a 'folder'";
    let folder = dunce::canonicalize(root.path()).unwrap().join(name);
    std::fs::create_dir(&folder).unwrap();
    let path = root.path().join("config.toml");
    std::fs::write(&path, source).unwrap();
    Config {
        _root: root,
        path,
        folder: folder.to_str().unwrap().into(),
    }
}

impl Config {
    fn text(&self) -> String {
        std::fs::read_to_string(&self.path).unwrap()
    }

    fn trusted(&self) -> Result<bool, String> {
        workspace_trusted(&self.path, Path::new(&self.folder))
    }
}

#[test]
fn an_answer_is_added_and_taken_out_without_touching_anything_else() {
    for source in [
        "",
        THEIRS,
        "model = \"x\"",
        "a = 1\r\n\r\n[tui]\r\nb = 2\r\n",
    ] {
        let on = config(source);
        assert_eq!(on.trusted(), Ok(false));
        assert_eq!(trust_folder(&on.path, &on.folder), Ok(true));
        assert!(on.text().starts_with(source));
        assert_eq!(on.trusted(), Ok(true));
        assert_eq!(lists(&on.path, &on.folder), Ok(true));
        assert_eq!(trust_folder(&on.path, &on.folder), Ok(false));

        assert_eq!(untrust_folder(&on.path, &on.folder), Ok(true));
        assert_eq!(on.text().trim_end(), source.trim_end());
        assert_eq!(untrust_folder(&on.path, &on.folder), Ok(false));
    }
}

#[test]
fn an_odd_folder_name_adds_exactly_one_entry() {
    for name in [
        #[cfg(unix)]
        "a \"quoted\" 'name'",
        #[cfg(unix)]
        "back\\slash\\",
        #[cfg(unix)]
        "two\nlines",
        #[cfg(unix)]
        "a]\n[projects.\"b\"]",
        "#] = [",
        "보고서 été 🗂",
    ] {
        let on = config(THEIRS);
        let folder = Path::new(&on.folder).join(name);
        std::fs::create_dir(&folder).unwrap();
        let folder = folder.to_str().unwrap();
        assert_eq!(trust_folder(&on.path, folder), Ok(true), "{name}");
        assert!(on.text().starts_with(THEIRS), "{name}");
        let mut wanted: Table = THEIRS.parse().unwrap();
        let entry = Table::from_iter([(LEVEL.to_string(), "trusted".into())]);
        projects(&mut wanted)
            .unwrap()
            .insert(folder.into(), Value::Table(entry));
        assert_eq!(on.text().parse::<Table>().unwrap(), wanted, "{name}");
        assert_eq!(workspace_trusted(&on.path, Path::new(folder)), Ok(true));

        assert_eq!(untrust_folder(&on.path, folder), Ok(true), "{name}");
        assert_eq!(on.text().trim_end(), THEIRS.trim_end(), "{name}");
    }
}

/// Settings linked from elsewhere, such as a dotfiles folder, keep their link
/// and what it names. Nobody is asked for an answer that could not be kept.
#[cfg(unix)]
#[test]
fn a_linked_settings_file_is_refused_and_stays_a_link() {
    let on = config("");
    let target = on.path.with_file_name("dotfiles.toml");
    std::fs::remove_file(&on.path).unwrap();
    std::os::unix::fs::symlink(&target, &on.path).unwrap();
    let trusted = format!(
        "[projects.{}]\n{LEVEL} = \"trusted\"\n",
        Value::from(on.folder.as_str())
    );
    for source in [THEIRS, &trusted] {
        std::fs::write(&target, source).unwrap();
        assert!(!settings_file(&on.path).takes_edits());
        assert!(trust_folder(&on.path, &on.folder).is_err());
        assert!(untrust_folder(&on.path, &on.folder).is_err());
        assert_eq!(std::fs::read_link(&on.path).unwrap(), target);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), source);
    }
}

#[test]
fn what_else_the_person_keeps_about_the_folder_stays() {
    let on = config("");
    trust_folder(&on.path, &on.folder).unwrap();
    std::fs::write(&on.path, format!("{}note = 1 # mine\n", on.text())).unwrap();
    assert_eq!(untrust_folder(&on.path, &on.folder), Ok(true));
    assert!(on.text().ends_with("]\nnote = 1 # mine\n"), "{}", on.text());
    assert_eq!(on.trusted(), Ok(false));

    // An answer goes below the header that is there, on its last line too.
    let kept = format!("{}\n[tui]\nb = 2\n", on.text());
    let header = on.text().replace("\nnote = 1 # mine\n", "");
    for source in [kept, header] {
        std::fs::write(&on.path, &source).unwrap();
        assert!(settings_file(&on.path).takes_edits());
        assert_eq!(trust_folder(&on.path, &on.folder), Ok(true), "{source}");
        assert_eq!(on.trusted(), Ok(true));
        let left = on.text().replace("trust_level = \"trusted\"\n", "");
        assert_eq!(left.trim_end(), source.trim_end());
    }
}

#[test]
fn another_answer_or_shape_is_left_as_it_is() {
    let on = config("");
    let key = toml::Value::from(on.folder.as_str()).to_string();
    for source in [
        format!("[projects.{key}]\ntrust_level = \"untrusted\"\n"),
        "projects = \"custom\"\n".into(),
        "not toml".into(),
    ] {
        std::fs::write(&on.path, &source).unwrap();
        assert!(on.trusted().is_err(), "{source}");
        assert!(trust_folder(&on.path, &on.folder).is_err(), "{source}");
        assert_eq!(on.text(), source);
    }
    let inline = format!("projects = {{ {key} = {{ trust_level = \"trusted\" }} }}\n");
    std::fs::write(&on.path, &inline).unwrap();
    assert!(untrust_folder(&on.path, &on.folder).is_err());
    assert_eq!(on.text(), inline);
    // Nobody is asked for an answer that could not be kept.
    let other = "projects = { \"/theirs\" = { trust_level = \"trusted\" } }\n";
    std::fs::write(&on.path, other).unwrap();
    assert_eq!(on.trusted(), Ok(false));
    assert!(!settings_file(&on.path).takes_edits());
    assert!(trust_folder(&on.path, &on.folder).is_err());
    assert_eq!(on.text(), other);
}

/// As Codex 0.179.0 does: the folder, the top of its checkout, the main folder.
#[test]
fn a_repositorys_answer_covers_its_folders_and_a_plain_folders_does_not() {
    let on = config("");
    let inside = Path::new(&on.folder).join("inside");
    std::fs::create_dir(&inside).unwrap();
    trust_folder(&on.path, &on.folder).unwrap();
    assert_eq!(workspace_trusted(&on.path, &inside), Ok(false));
    std::fs::create_dir(Path::new(&on.folder).join(".git")).unwrap();
    assert_eq!(workspace_trusted(&on.path, &inside), Ok(true));
}
