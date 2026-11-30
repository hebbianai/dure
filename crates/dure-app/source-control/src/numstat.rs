use std::collections::HashMap;

use serde::Serialize;

/// One changed file, as a comparison reported it.
///
/// Serialized in the desktop's IPC shape. The gateway maps it into the phone's
/// own document instead.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChange {
    pub path: String,
    /// git's own status letter (`A`, `M`, `D`, `R`, `C`, `T`, `U`), or `?`
    /// for an untracked file a status walk found.
    pub status: String,
    /// Where a renamed or copied file came from. The half that says what
    /// moved.
    pub old_path: Option<String>,
    /// Absent for a binary file. Absent, not zero: `+0 −0` reads as
    /// "unchanged" for a file that changed.
    pub added: Option<u32>,
    pub deleted: Option<u32>,
}

/// Parse one `git diff --raw --numstat -z` (or `git show` with the same
/// flags) answer.
///
/// The raw block comes first and gives each path its status letter
/// (`:<modes> <shas> <status>\0PATH\0`, or `R<score>\0OLD\0NEW\0` for a
/// rename or copy). The numstat block follows and gives the ± counts
/// (`ADD\tDEL\tPATH\0`, or `ADD\tDEL\t\0OLD\0NEW\0` for a rename or copy, with
/// `-` for both counts of a binary file). The rename form — an empty third
/// field means two more records follow — is the part that is easy to get
/// wrong: missing it shifts every following file by one, which looks like
/// data rather than a bug.
#[must_use]
pub fn parse_raw_numstat(output: &str) -> Vec<FileChange> {
    let mut statuses: HashMap<&str, char> = HashMap::new();
    let mut rows: Vec<FileChange> = Vec::new();
    let mut records = output.split('\0');
    while let Some(record) = records.next() {
        if record.is_empty() {
            continue;
        }
        if let Some(meta) = record.strip_prefix(':') {
            let letter = meta
                .split_whitespace()
                .last()
                .and_then(|field| field.chars().next())
                .unwrap_or('M');
            if letter == 'R' || letter == 'C' {
                let _old = records.next();
            }
            statuses.insert(records.next().unwrap_or(""), letter);
            continue;
        }
        let mut fields = record.splitn(3, '\t');
        // A binary file prints `-` for both counts; that parse fails and the
        // count stays absent, which is the answer.
        let added = fields.next().unwrap_or("").trim().parse::<u32>().ok();
        let deleted = fields.next().unwrap_or("").trim().parse::<u32>().ok();
        let path = fields.next().unwrap_or("");
        if path.is_empty() {
            let old = records.next().unwrap_or("").to_string();
            let new = records.next().unwrap_or("").to_string();
            if !new.is_empty() {
                rows.push(FileChange {
                    path: new,
                    status: "R".to_string(),
                    old_path: Some(old),
                    added,
                    deleted,
                });
            }
        } else {
            rows.push(FileChange {
                path: path.to_string(),
                status: "M".to_string(),
                old_path: None,
                added,
                deleted,
            });
        }
    }
    for row in &mut rows {
        if let Some(letter) = statuses.get(row.path.as_str()) {
            row.status = letter.to_string();
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::{FileChange, parse_raw_numstat};

    fn change(path: &str, status: &str, added: Option<u32>, deleted: Option<u32>) -> FileChange {
        FileChange {
            path: path.to_string(),
            status: status.to_string(),
            old_path: None,
            added,
            deleted,
        }
    }

    #[test]
    fn a_diff_carries_status_letters_and_line_counts() {
        let recorded = ":100644 100644 aaa bbb M\0src/app.ts\0\
:100644 100644 ccc ddd A\0src/new.ts\0\
14\t3\tsrc/app.ts\0\
9\t0\tsrc/new.ts\0";

        assert_eq!(
            parse_raw_numstat(recorded),
            vec![
                change("src/app.ts", "M", Some(14), Some(3)),
                change("src/new.ts", "A", Some(9), Some(0)),
            ]
        );
    }

    /// A rename spends three records in each block. Getting this wrong shifts
    /// every following file by one, which looks like data rather than a bug.
    #[test]
    fn a_rename_carries_the_path_it_came_from_and_the_next_file_stays_itself() {
        let recorded = ":100644 100644 aaa bbb R100\0src/old.ts\0src/new.ts\0\
:100644 100644 ccc ddd M\0other.ts\0\
2\t0\t\0src/old.ts\0src/new.ts\0\
1\t1\tother.ts\0";

        assert_eq!(
            parse_raw_numstat(recorded),
            vec![
                FileChange {
                    old_path: Some("src/old.ts".to_string()),
                    ..change("src/new.ts", "R", Some(2), Some(0))
                },
                change("other.ts", "M", Some(1), Some(1)),
            ]
        );
    }

    /// A copy uses the rename form in both blocks, and keeps its own letter.
    #[test]
    fn a_copy_keeps_its_own_letter() {
        let recorded = ":100644 100644 aaa bbb C075\0src/a.ts\0src/b.ts\0\
4\t1\t\0src/a.ts\0src/b.ts\0";

        assert_eq!(
            parse_raw_numstat(recorded),
            vec![FileChange {
                old_path: Some("src/a.ts".to_string()),
                ..change("src/b.ts", "C", Some(4), Some(1))
            }]
        );
    }

    /// A binary file prints `-` for both counts. Parsing that as 0 would draw
    /// `+0 −0` for a file that changed.
    #[test]
    fn a_binary_file_has_no_counts_rather_than_zero() {
        assert_eq!(
            parse_raw_numstat(":100644 100644 aaa bbb M\0logo.png\0-\t-\tlogo.png\0"),
            vec![change("logo.png", "M", None, None)]
        );
    }

    /// The full `git diff --raw --numstat -z -M` shape: plain, binary and
    /// rename rows together, in the order the numstat block lists them.
    #[test]
    fn plain_binary_and_rename_rows_read_together() {
        let recorded = ":100644 100644 422c2b7 de98044 M\0src/a.rs\0\
:100644 100644 1111111 2222222 A\0assets/logo.png\0\
:100644 100644 587be6b b77b4eb R050\0old/name.rs\0new/name.rs\0\
3\t1\tsrc/a.rs\0-\t-\tassets/logo.png\x005\t0\t\0old/name.rs\0new/name.rs\0";

        assert_eq!(
            parse_raw_numstat(recorded),
            vec![
                change("src/a.rs", "M", Some(3), Some(1)),
                change("assets/logo.png", "A", None, None),
                FileChange {
                    old_path: Some("old/name.rs".to_string()),
                    ..change("new/name.rs", "R", Some(5), Some(0))
                },
            ]
        );
    }

    /// Without a raw record for a row, a plain row reads as modified and a
    /// rename row as renamed — never a letter the numstat row contradicts.
    #[test]
    fn a_row_without_a_raw_record_keeps_the_shape_numstat_gave_it() {
        assert_eq!(
            parse_raw_numstat("1\t0\tplain.ts\x002\t2\t\0from.ts\0to.ts\0"),
            vec![
                change("plain.ts", "M", Some(1), Some(0)),
                FileChange {
                    old_path: Some("from.ts".to_string()),
                    ..change("to.ts", "R", Some(2), Some(2))
                },
            ]
        );
    }

    #[test]
    fn nothing_changed_is_an_empty_list() {
        assert!(parse_raw_numstat("").is_empty());
    }

    /// The desktop's IPC reads camelCase field names.
    #[test]
    fn serializes_in_the_desktop_ipc_shape() {
        let json = serde_json::to_value(FileChange {
            old_path: Some("a".to_string()),
            ..change("b", "R", None, Some(1))
        })
        .expect("serialize");

        assert_eq!(
            json,
            serde_json::json!({
                "path": "b",
                "status": "R",
                "oldPath": "a",
                "added": null,
                "deleted": 1,
            })
        );
    }
}
