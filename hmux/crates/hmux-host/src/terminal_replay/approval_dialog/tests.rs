use super::*;

pub(super) const COLUMNS: usize = 40;

/// `rows` as the screen shows them, with Korean two columns wide.
pub(super) fn screen(rows: &[String]) -> Vec<Vec<RowCell>> {
    rows.iter()
        .map(|row| {
            let mut cells = Vec::new();
            for character in row.chars() {
                if character == ' ' {
                    cells.push(RowCell::Blank);
                    continue;
                }
                cells.push(RowCell::Text {
                    text: character.into(),
                    bold: false,
                    faint: false,
                });
                if ('가'..='힣').contains(&character) {
                    cells.push(RowCell::WideTail);
                }
            }
            assert!(cells.len() <= COLUMNS, "{row}");
            cells.resize(COLUMNS, RowCell::Blank);
            cells
        })
        .collect()
}

fn asks_for(lines: &[&str]) -> AgentApprovalDialogDrawing {
    AgentApprovalDialogDrawing {
        titles: vec!["Bash command".into()],
        subjects: vec![],
        lines: lines.iter().map(|line| (*line).into()).collect(),
        more_lines: false,
        questions: vec!["Do you want to proceed?".into()],
        first_option: "1. Yes".into(),
        hint: "esc to cancel".into(),
        keys: vec!["1".into(), "Escape".into()],
        always: None,
    }
}

/// The dialog as Claude Code 2.1.346 draws it below `head`, around `request`.
fn drawn(head: &[&str], request: &[&str]) -> Vec<String> {
    drawn_with(
        head,
        request,
        &[
            "   2. Yes, and don’t ask again for:",
            "      cargo *",
            "   3. No",
        ],
    )
}

/// That dialog with `options` after the first.
fn drawn_with(head: &[&str], request: &[&str], options: &[&str]) -> Vec<String> {
    let (top, rule) = ("─".repeat(COLUMNS), "╌".repeat(COLUMNS));
    let asks = [
        &*rule,
        "",
        " Rule Bash from user settings says to ask.",
        "",
        " Do you want to proceed?",
        " ❯ 1. Yes",
    ];
    let hints = ["", " tab to amend · esc to", " cancel", ""];
    ["❯ START", "", &*top]
        .iter()
        .chain(head)
        .chain(&["", &*rule])
        .chain(request)
        .chain(&asks)
        .chain(options)
        .chain(&hints)
        .map(|row| row.chars().take(COLUMNS).collect())
        .collect()
}

fn pointer(rows: &[String]) -> (u16, u16) {
    let row = rows.iter().rposition(|row| row.starts_with(" ❯"));
    (u16::try_from(row.unwrap_or(0)).unwrap(), 1)
}

fn takes_keys(
    dialog: &AgentApprovalDialogDrawing,
    rows: &[Vec<RowCell>],
    cursor: (u16, u16),
    known: Option<usize>,
) -> bool {
    shown(dialog, rows, cursor, known).is_some()
}

fn takes(dialog: &AgentApprovalDialogDrawing, rows: &[String]) -> bool {
    takes_keys(dialog, &screen(rows), pointer(rows), None)
}

/// A dialog that counts more requests waiting than the Host knows of may
/// take its answer for one the Host does not know.
#[test]
fn a_dialog_takes_keys_only_for_as_many_requests_as_are_known() {
    let test = asks_for(&["cargo test"]);
    for (head, known, takes) in [
        (" Bash command", Some(1), true),
        (" Bash command                     1 of 2", Some(2), true),
        (" Bash command                     2 of 3", Some(4), true),
        (" Bash command                     1 of 2", Some(1), false),
        (" Bash command                     1 of 3", Some(2), false),
        (" Bash command                     1 of 3", None, true),
    ] {
        let rows = drawn(&[head], &[" cargo test"]);
        assert_eq!(
            takes_keys(&test, &screen(&rows), pointer(&rows), known),
            takes,
            "{head:?} {known:?}"
        );
    }
}

#[test]
fn a_dialog_takes_keys_where_it_is_drawn_whole() {
    let test = asks_for(&["cargo test"]);
    for (head, plain) in [
        (&[" Bash command"][..], true),
        (&[" Bash command", " Run the tests"], true),
        (&[" Bash command                     1 of 12"], true),
        (&[" Bash command                     1 of it"], false),
        (&[" Bash command 1 of 2"], false),
        (&[" Bash command · unsandboxed"], false),
        (&[" Bash command · unsandboxed       1 of 2"], false),
        (&[" Bash command · from the Plan agent"], false),
    ] {
        let rows = drawn(head, &[" cargo test"]);
        assert_eq!(takes(&test, &rows), plain, "{head:?}");
    }
    let rows = drawn(&[" Bash command"], &[" cargo test"]);
    assert!(
        !takes_keys(&test, &screen(&rows), (0, 0), None),
        "the cursor"
    );
    for (case, at, row) in [
        ("another title", 3, " Read file"),
        ("another command", 6, " cargo test --all"),
        ("less of the command", 6, " cargo tes"),
        ("another question", 11, " Really? Do you want to proceed?"),
        ("another first option", 12, " ❯ 1. Yes, and more"),
        ("a first option that goes on", 13, "      and more"),
        ("no second option", 13, ""),
        ("two pointers", 13, " ❯ 2. Yes"),
        ("another number", 15, "   4. No"),
        ("no hint", 18, " close"),
        ("something below", 19, "❯ hello"),
        (
            "a message below",
            19,
            " Send or clear your message to answer",
        ),
    ] {
        let mut rows = rows.clone();
        rows[at] = row.into();
        assert!(!takes(&test, &rows), "{case}");
    }
    let longer = drawn(&[" Bash command"], &[" cargo test", " and more"]);
    assert!(!takes(&test, &longer), "more than it");
    // Cut at either end, or with the composer below it.
    assert!(!takes(&test, &rows[4..]));
    assert!(!takes(&test, &rows[..17]));
    let composer = ["─".repeat(COLUMNS), "❯ hello".into(), "─".repeat(COLUMNS)];
    let rows = [&rows[..], &composer].concat();
    assert!(!takes(&test, &rows));
}

/// The dialog with `notes` between its request and its question.
fn drawn_noting(notes: &[&str]) -> Vec<String> {
    let rows = drawn(&[" Bash command"], &[" cargo test"]);
    let at = rows
        .iter()
        .position(|row| row.starts_with(" Rule Bash"))
        .unwrap();
    let notes: Vec<String> = notes.iter().map(|note| (*note).into()).collect();
    [&rows[..at], &notes, &rows[at + 1..]].concat()
}

/// Why the program asks is the first text under the request, whole: on 40
/// columns a text behind a gutter wraps at 36, one without at 38 (#2704).
/// Where it is unclear where that text ends, the program says none.
#[test]
fn the_first_text_under_the_request_says_why_it_asks() {
    let test = asks_for(&["cargo test"]);
    let reason = |notes: &[&str]| {
        let rows = drawn_noting(notes);
        let shown = shown(&test, &screen(&rows), pointer(&rows), None);
        shown.expect("the dialog takes its keys").reason
    };
    let danger = " │ Dangerous rm operation on '*': it";
    for (notes, said) in [
        (&[][..], None),
        (&[" Rule says to ask."], Some("Rule says to ask.")),
        // A hint, or another text, starts where its first word would have
        // fitted on the row above.
        (
            &[" Rule says to ask.", " /permissions to update rules"],
            Some("Rule says to ask."),
        ),
        (
            &[" A variable can't be checked", " Rule says to ask."],
            Some("A variable can't be checked"),
        ),
        (
            &[
                danger,
                " │ can't tell what that removes",
                " ⚠ Blocked in 1:58",
            ],
            Some("Dangerous rm operation on '*': it can't tell what that removes"),
        ),
        (
            &[
                danger,
                " │ can't tell what that removes",
                " │ Rule says to ask.",
            ],
            Some("Dangerous rm operation on '*': it can't tell what that removes"),
        ),
        (
            &["", danger, " │ can't tell", "", " Rule says to ask."],
            Some("Dangerous rm operation on '*': it can't tell"),
        ),
        // Without a gutter, a row whose first word would not have fitted
        // above may start another text: the hint, or the time it waits.
        (
            &[
                " Rule says to ask, as user settings",
                " /permissions to update rules",
            ],
            None,
        ),
        (
            &[" ⚠ Claude Code will block this request", " in 1:58"],
            None,
        ),
        // A full row may end in a broken word, and one that reaches the end
        // of the screen may be cut, also after the first.
        (&[" │ Dangerous rm operation on '*': it ca"], None),
        (&[" │ Dangerous rm operation on '*': it can"], None),
        (&[" Dangerous rm operation on '*': it canno"], None),
        (&[danger, " │ can't tell what that removes, or mor"], None),
        (&[danger, " │ can't tell what that removes, or more"], None),
        // A row that starts elsewhere than the text may go on it, or not.
        (
            &[" ⚠ Claude Code will block this request", "   in 1:58"],
            None,
        ),
        (&[danger, " │   can't tell"], None),
    ] {
        assert_eq!(reason(notes).as_deref(), said, "{notes:?}");
    }
}

/// A line is broken only where its next word does not fit, with the blank
/// before that word on the next row. Any other end of a row ends its line.
#[test]
fn the_rows_of_a_request_are_its_lines() {
    let one_line = "git status # tidy up the whole working tree now";
    let wrapped = &[" │ git status # tidy up the whole", " │  working tree now"];
    let cases: &[(&[&str], &[&str], bool)] = &[
        (&[one_line], wrapped, true),
        (
            &["git status # tidy up the whole", " working tree now"],
            &[" │ git status # tidy up", " │  the whole working tree now"],
            false,
        ),
        (
            &["git status # tidy", "ls -a"],
            &[" │ git status # tidy", " │ ls -a"],
            true,
        ),
        // A newline is not a blank.
        (
            &["git status # tidy ls -a"],
            &[" │ git status # tidy", " │ ls -a"],
            false,
        ),
        (
            &["git status # tidy ls -a"],
            &[" │ git status # tidy", " │  ls -a"],
            false,
        ),
        (
            &["git status # tidy", "ls -a"],
            &[" git status # tidy ls -a"],
            false,
        ),
        // Blank and indented lines.
        (&["a", "", "  b", ""], &[" │ a", " │", " │   b", " │"], true),
        (&["a", "  b"], &[" │ a", " │  b"], false),
        // A word that does not fit a row with its blank starts where it stands.
        (
            &["echo a 0123456789012345678901234567890123456789 b"],
            &[
                " │ echo a 01234567890123456789012345678",
                " │ 90123456789 b",
            ],
            true,
        ),
        (
            &["echo a 0123456789012345678901234567890123456789 b"],
            &[
                " │ echo a",
                " │  01234567890123456789012345678901234",
                " │ 56789 b",
            ],
            false,
        ),
        (
            &["echo a", " 0123456789012345678901234567890123456789 b"],
            &[
                " │ echo a",
                " │  01234567890123456789012345678901234",
                " │ 56789 b",
            ],
            true,
        ),
        // It breaks where the row is full, also before a character of two
        // columns that misses one.
        (
            &["ls 0123456789012345678901234567890123456789"],
            &[" │ ls 01234567890123456789", " │ 01234567890123456789"],
            false,
        ),
        (
            &["a가나다라마바사아자차카타파하가나다라"],
            &[" │ a가나다라마바사아자차카타파하가나다", " │ 라"],
            true,
        ),
        // One row of it stands without the gutter.
        (&["a", "b"], &[" │ a", " b"], false),
    ];
    for (lines, rows, takes_it) in cases {
        let rows = drawn(&[" Bash command"], rows);
        assert_eq!(takes(&asks_for(lines), &rows), *takes_it, "{lines:?}");
    }
}

/// A file is named under the title, and a change to it follows.
#[test]
fn a_dialog_about_a_file_names_it() {
    let dialog = AgentApprovalDialogDrawing {
        titles: vec!["Create file".into()],
        subjects: vec!["/repo/notes/a.txt".into(), "notes/a.txt".into()],
        more_lines: true,
        ..asks_for(&[])
    };
    let content = [" 1 a change"];
    for (file, named) in [
        (" notes/a.txt", true),
        (" /repo/notes/a.txt", true),
        (" a.txt", false),
        (" notes/a.txt2", false),
        (" notes/b.txt", false),
    ] {
        let rows = drawn(&[" Create file", file], &content);
        assert_eq!(takes(&dialog, &rows), named, "{file}");
    }
    assert!(!takes(&dialog, &drawn(&[" Create file"], &content)));
}

/// However narrow the screen or little is on it, nothing reads as the dialog.
#[test]
fn a_screen_too_small_for_it_shows_no_dialog() {
    let whole = screen(&drawn(&[" Bash command"], &[" │ a b", " │  c"]));
    let dialog = asks_for(&["a b c"]);
    for columns in 0..COLUMNS {
        let rows: Vec<_> = whole.iter().map(|row| row[..columns].to_vec()).collect();
        for count in 0..=rows.len() {
            assert!(
                !takes_keys(&dialog, &rows[..count], (12, 1), None),
                "{columns}"
            );
        }
    }
}

fn saves_a_rule(lines: &[&str]) -> AgentApprovalDialogDrawing {
    AgentApprovalDialogDrawing {
        always: Some(AgentApprovalDialogAlways {
            key: "2".into(),
            before: "Yes, and don’t ask again for: ".into(),
            saved_before: "Bash(".into(),
            saved_after: ")".into(),
        }),
        ..asks_for(lines)
    }
}

fn rule_shown(dialog: &AgentApprovalDialogDrawing, rows: &[String]) -> Option<Option<String>> {
    shown(dialog, &screen(rows), pointer(rows), None).map(|shown| shown.always)
}

#[test]
fn an_option_that_saves_a_rule_shows_it_on_its_row() {
    let dialog = saves_a_rule(&["npm run build"]);
    let with = |options: &[&str]| {
        rule_shown(
            &dialog,
            &drawn_with(&[" Bash command"], &[" npm run build"], options),
        )
    };
    let auto = "   3. Yes, and switch to auto mode";
    assert_eq!(
        with(&["   2. Yes, and don’t ask again for: ls", auto, "   4. No"]),
        Some(Some("ls".into()))
    );
    // A rule wrapped onto the next row, or cut, is not all of it.
    assert_eq!(
        with(&[
            "   2. Yes, and don’t ask again for:",
            "      npm *",
            "   3. No"
        ]),
        Some(None)
    );
    assert_eq!(
        with(&[
            "   2. Yes, and don’t ask again for: npm",
            "      run *",
            "   3. No"
        ]),
        Some(None)
    );
    assert_eq!(
        with(&["   2. Yes, and don’t ask again for: l…", "   3. No"]),
        Some(None)
    );
    // A row up to the end of the screen may be cut where a pane shrank.
    assert_eq!(
        with(&["   2. Yes, and don’t ask again for: ls *", "   3. No"]),
        Some(None)
    );
    // An `ask` rule leaves the dialog with Yes and No; other options save
    // something else.
    assert_eq!(with(&["   2. No"]), Some(None));
    assert_eq!(
        with(&["   2. Yes, and don't ask again for npm", "   3. No"]),
        Some(None)
    );
    assert_eq!(
        with(&["   2. Yes, and don’t ask again for: ", "   3. No"]),
        Some(None)
    );
    // A dialog that does not describe the option reads no rule.
    let plain = asks_for(&["npm run build"]);
    let rows = drawn_with(
        &[" Bash command"],
        &[" npm run build"],
        &["   2. Yes, and don’t ask again for: ls", "   3. No"],
    );
    assert_eq!(rule_shown(&plain, &rows), Some(None));
}
