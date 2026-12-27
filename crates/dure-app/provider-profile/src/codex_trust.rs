//! Codex's folder trust: `[projects."<path>"]` with a `trust_level` in its
//! `config.toml`. Dure adds or takes out those two lines and leaves every other
//! byte, comments included, as the person wrote it.

use std::path::Path;

use toml::{Table, Value};

use crate::read_settings_file;
use crate::trust_file::TrustFile;

const MAX_CONFIG_BYTES: u64 = 16 * 1024 * 1024;
const LEVEL: &str = "trust_level";

pub(crate) fn settings_file(path: &Path) -> TrustFile<'_> {
    TrustFile {
        path,
        name: "Codex settings",
        max_bytes: MAX_CONFIG_BYTES,
        takes_entries: |source| {
            // One more table finds no place where `projects` is written inline.
            std::str::from_utf8(source)
                .is_ok_and(|source| parse(&format!("{source}\n[projects.\"\"]\n")).is_ok())
        },
    }
}

/// Whether Codex starts in `workspace` without its folder question.
///
/// Codex 0.179.0 goes by the entry for the folder itself, then the top of its
/// checkout, then the repository's main folder. A plain folder above says
/// nothing. An answer other than trusted is the person's own choice, which no
/// question of Dure's goes against: that is an error here.
pub(crate) fn workspace_trusted(config: &Path, workspace: &Path) -> Result<bool, String> {
    let document = read(config)?;
    let workspace =
        dunce::canonicalize(workspace).map_err(|_| "workspace is unavailable".to_string())?;
    let checkout = workspace
        .ancestors()
        .find(|folder| std::fs::symlink_metadata(folder.join(".git")).is_ok());
    let repository = checkout.and_then(dure_git_checkout::linked_worktree_repository);
    let levels = [Some(workspace.as_path()), checkout, repository.as_deref()]
        .into_iter()
        .flatten()
        .filter_map(Path::to_str);
    for folder in levels {
        match level(&document, folder)? {
            Some("trusted") => return Ok(true),
            Some(_) => return Err("the person chose not to trust this folder".into()),
            None => {}
        }
    }
    Ok(false)
}

/// Whether exactly `folder` is recorded as trusted.
pub(crate) fn lists(config: &Path, folder: &str) -> Result<bool, String> {
    let folder = crate::trust_file::folder_key(folder);
    Ok(level(&read(config)?, folder)? == Some("trusted"))
}

/// Adds the person's answer for `folder`, and says whether it wrote. Nothing is
/// written where Codex would not ask, or over another answer.
pub(crate) fn trust_folder(config: &Path, folder: &str) -> Result<bool, String> {
    let folder = crate::trust_file::folder_key(folder);
    if workspace_trusted(config, Path::new(folder))? {
        return Ok(false);
    }
    settings_file(config).edit_text(|source| {
        let mut wanted = parse(source)?;
        if level(&wanted, folder)?.is_some() {
            return Err("Codex settings already have an answer for this folder".into());
        }
        let folder = &kept_as(projects(&mut wanted)?, folder);
        projects(&mut wanted)?
            .entry(folder)
            .or_insert_with(|| Value::Table(Table::new()))
            .as_table_mut()
            .ok_or("a Codex project is not a table")?
            .insert(LEVEL.into(), "trusted".into());
        if source.lines().any(|line| names(line, folder)) {
            return only(with_level(source, folder), &wanted).map(Some);
        }
        let gap = match source {
            "" => "",
            source if source.ends_with('\n') => "\n",
            _ => "\n\n",
        };
        let added = Table::from_iter([(
            "projects".to_string(),
            Value::Table(Table::from_iter([(
                folder.to_string(),
                Value::Table(Table::from_iter([(LEVEL.to_string(), "trusted".into())])),
            )])),
        )]);
        let added = toml::to_string(&added).map_err(|error| error.to_string())?;
        only(format!("{source}{gap}{added}"), &wanted).map(Some)
    })
}

/// Takes out the answer for exactly `folder` that Dure wrote.
pub(crate) fn untrust_folder(config: &Path, folder: &str) -> Result<bool, String> {
    let folder = crate::trust_file::folder_key(folder);
    settings_file(config).edit_text(|source| {
        let mut wanted = parse(source)?;
        if level(&wanted, folder)? != Some("trusted") {
            return Ok(None);
        }
        let folder = &kept_as(projects(&mut wanted)?, folder);
        let project = projects(&mut wanted)?
            .get_mut(folder)
            .and_then(Value::as_table_mut)
            .ok_or("a Codex project is not a table")?;
        project.remove(LEVEL);
        let emptied = project.is_empty();
        if emptied {
            projects(&mut wanted)?.remove(folder);
        }
        only(without_level(source, folder, emptied), &wanted).map(Some)
    })
}

/// `source` with the trust line right below this folder's own header.
fn with_level(source: &str, folder: &str) -> String {
    source
        .split_inclusive('\n')
        .flat_map(|line| {
            let level = match (names(line, folder), line.ends_with('\n')) {
                (false, _) => "",
                (true, true) => "trust_level = \"trusted\"\n",
                (true, false) => "\ntrust_level = \"trusted\"\n",
            };
            [line, level]
        })
        .collect()
}

/// `source` without the trust line below this folder's own header, and without
/// that header when nothing else is below it.
fn without_level(source: &str, folder: &str, emptied: bool) -> String {
    let mut inside = false;
    source
        .split_inclusive('\n')
        .filter(|line| {
            if line.trim_start().starts_with('[') {
                inside = names(line, folder);
                return !(inside && emptied);
            }
            !(inside && parse(line).is_ok_and(|line| line.contains_key(LEVEL)))
        })
        .collect()
}

/// Whether this line is the header of `folder`'s table.
fn names(line: &str, folder: &str) -> bool {
    parse(line).is_ok_and(|header| {
        header
            .get("projects")
            .and_then(Value::as_table)
            .and_then(|projects| projects.get(folder))
            .and_then(Value::as_table)
            .is_some_and(Table::is_empty)
    })
}

/// `next` when it says exactly what `wanted` does. An entry written in another
/// shape, such as an inline table, is left to the person.
fn only(next: String, wanted: &Table) -> Result<String, String> {
    const KEPT: &str = "Codex settings keep this folder in a way Dure doesn't edit";
    let mut said = parse(&next).map_err(|_| KEPT)?;
    let mut wanted = wanted.clone();
    for document in [&mut said, &mut wanted] {
        if projects(document)?.is_empty() {
            document.remove("projects");
        }
    }
    if said == wanted {
        Ok(next)
    } else {
        Err(KEPT.into())
    }
}

fn read(config: &Path) -> Result<Table, String> {
    match read_settings_file(config)? {
        None => Ok(Table::new()),
        Some((source, _)) if source.len() as u64 > MAX_CONFIG_BYTES => {
            Err("Codex settings are not a readable settings file".into())
        }
        Some((source, _)) => {
            parse(std::str::from_utf8(&source).map_err(|error| error.to_string())?)
        }
    }
}

/// Never says what is in the file: a mistake in it may be beside a token.
fn parse(source: &str) -> Result<Table, String> {
    source
        .parse()
        .map_err(|_| "Codex settings are not valid TOML".to_string())
}

fn projects(document: &mut Table) -> Result<&mut Table, String> {
    document
        .entry("projects")
        .or_insert_with(|| Value::Table(Table::new()))
        .as_table_mut()
        .ok_or_else(|| "Codex projects are not a table".into())
}

/// The name `folder` has in Codex's settings, or gets there. On Windows Codex
/// looks for it in lower case first and then in any, so an answer the person
/// gave in Codex can be spelled in another case than the folder.
fn kept_as(projects: &Table, folder: &str) -> String {
    let lower = folder.to_ascii_lowercase();
    if cfg!(not(windows)) {
        folder.into()
    } else if projects.contains_key(&lower) {
        lower
    } else {
        let mut keys = projects.keys();
        keys.find(|key| key.eq_ignore_ascii_case(folder))
            .map_or_else(|| folder.into(), Clone::clone)
    }
}

fn level<'a>(document: &'a Table, folder: &str) -> Result<Option<&'a str>, String> {
    let Some(projects) = document.get("projects") else {
        return Ok(None);
    };
    let projects = projects
        .as_table()
        .ok_or("Codex projects are not a table")?;
    let level = projects
        .get(&kept_as(projects, folder))
        .and_then(|project| project.get(LEVEL));
    level.map_or(Ok(None), |level| {
        level
            .as_str()
            .map(Some)
            .ok_or_else(|| "a Codex trust level is not text".into())
    })
}

#[cfg(test)]
#[path = "codex_trust_tests.rs"]
mod tests;
