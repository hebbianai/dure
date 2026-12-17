use super::super::tests::{COLUMNS, screen};
use super::*;
use crate::local_protocol::AgentQuestionOption;

fn asked() -> AgentQuestion {
    AgentQuestion {
        header: "Database".into(),
        question: "Which database should the service use?".into(),
        options: vec![
            AgentQuestionOption {
                label: "PostgreSQL".into(),
                description: "Relational, with the team's tooling".into(),
            },
            AgentQuestionOption {
                label: "SQLite".into(),
                description: String::new(),
            },
        ],
        multi_select: false,
        other_answer: true,
    }
}

fn drawing() -> AgentQuestionDialogDrawing {
    AgentQuestionDialogDrawing {
        title: "Ask · Database".into(),
        other_option: Some("Type something else".into()),
        hint: "enter to select".into(),
        keys: vec!["1".into(), "2".into()],
    }
}

/// The dialog of `asked()` as Claude Code draws it, `question` and `options`
/// wrapped as it wraps them for a pane of `COLUMNS`.
fn drawn_with(question: &[&str], options: &[&str]) -> Vec<String> {
    let top = "─".repeat(COLUMNS);
    let hints = [
        "",
        "  ↑/↓ to navigate · enter to select ·",
        "  esc to cancel",
        "",
    ];
    ["❯ START", "", &*top, "  Ask · Database", ""]
        .iter()
        .chain(question)
        .chain(options)
        .chain(&hints)
        .map(|row| (*row).to_owned())
        .collect()
}

const OPTIONS: &[&str] = &[
    "  ❯ 1. PostgreSQL",
    "       Relational, with the team's",
    "       tooling",
    "    2. SQLite",
    "    3. Type something else",
];

fn drawn() -> Vec<String> {
    drawn_with(
        &["  │ Which database should the service", "  │ use?"],
        OPTIONS,
    )
}

/// Where the pointer is drawn.
fn pointer(rows: &[String]) -> (u16, u16) {
    let row = rows.iter().position(|row| row.starts_with("  ❯"));
    (u16::try_from(row.unwrap()).unwrap(), 2)
}

fn shown_on(question: &AgentQuestion, rows: &[String]) -> bool {
    shown(question, &drawing(), &screen(rows), pointer(rows))
}

fn takes(rows: &[String]) -> bool {
    shown_on(&asked(), rows)
}

#[test]
fn a_question_takes_keys_where_its_dialog_is_drawn_whole() {
    assert!(takes(&drawn()));
    let one_row = drawn_with(&["  Which database should the service use?"], OPTIONS);
    assert!(takes(&one_row), "a question on one row has no gutter");

    let rows = drawn();
    let below = (pointer(&rows).0 + 1, 2);
    assert!(
        !shown(&asked(), &drawing(), &screen(&rows), below),
        "the cursor is elsewhere"
    );
    let mut cut = rows.clone();
    cut.drain(..3);
    assert!(!takes(&cut), "its top is scrolled away");
    let mut under = rows.clone();
    under.push("  /model  Switch the model".into());
    assert!(!takes(&under), "something is drawn under it");
}

#[test]
fn a_question_takes_keys_only_while_it_asks_what_was_asked() {
    let with_title = |title: &str| {
        let mut rows = drawn();
        rows[3] = title.into();
        rows
    };
    assert!(!takes(&with_title("  Ask · Cache")));
    assert!(!takes(&with_title("  Ask  Database   Submit")));
    let mut other = asked();
    other.question = "Which database should the service use now?".into();
    assert!(!shown_on(&other, &drawn()));
    assert!(
        !takes(&drawn_with(
            &["  │ Which database should the service", "  use?"],
            OPTIONS
        )),
        "the gutter stops"
    );
}

#[test]
fn a_question_takes_keys_only_with_its_options_as_asked() {
    let with_options =
        |options: &[&str]| drawn_with(&["  Which database should the service use?"], options);
    for options in [
        // Moved to the second option.
        &[
            "    1. PostgreSQL",
            "       Relational, with the team's",
            "       tooling",
            "  ❯ 2. SQLite",
            "    3. Type something else",
        ][..],
        // In another order.
        &[
            "  ❯ 1. SQLite",
            "    2. PostgreSQL",
            "       Relational, with the team's",
            "       tooling",
            "    3. Type something else",
        ],
        // Another label, or one cut.
        &[
            "  ❯ 1. PostgreSQL",
            "       Relational, with the team's",
            "       tooling",
            "    2. SQLite 3",
            "    3. Type something else",
        ],
        &[
            "  ❯ 1. PostgreS…",
            "       Relational, with the team's",
            "       tooling",
            "    2. SQLite",
            "    3. Type something else",
        ],
        // Another description, or one more.
        &[
            "  ❯ 1. PostgreSQL",
            "       Relational",
            "    2. SQLite",
            "    3. Type something else",
        ],
        &[
            "  ❯ 1. PostgreSQL",
            "       Relational, with the team's",
            "       tooling",
            "    2. SQLite",
            "       One file",
            "    3. Type something else",
        ],
        // One option more, or the answer in the person's own words missing.
        &[
            "  ❯ 1. PostgreSQL",
            "       Relational, with the team's",
            "       tooling",
            "    2. SQLite",
            "    3. MySQL",
            "    4. Type something else",
        ],
        &[
            "  ❯ 1. PostgreSQL",
            "       Relational, with the team's",
            "       tooling",
            "    2. SQLite",
        ],
        // Numbered otherwise.
        &[
            "  ❯ 1. PostgreSQL",
            "       Relational, with the team's",
            "       tooling",
            "    3. SQLite",
            "    4. Type something else",
        ],
    ] {
        let rows = with_options(options);
        assert!(!takes(&rows), "{options:#?}");
    }
    assert!(takes(&with_options(OPTIONS)));

    let mut without_other = asked();
    without_other.other_answer = false;
    let drawing = AgentQuestionDialogDrawing {
        other_option: None,
        ..drawing()
    };
    let rows = with_options(&OPTIONS[..4]);
    assert!(shown(
        &without_other,
        &drawing,
        &screen(&rows),
        pointer(&rows)
    ));
}

#[test]
fn a_question_takes_keys_only_beside_its_hint() {
    let mut rows = drawn();
    let hints = rows.len() - 3;
    rows[hints] = "  ↑/↓ to navigate ·".into();
    assert!(!takes(&rows));
}
