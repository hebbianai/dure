//! What the store reports of a slow statement.
//!
//! The store's connections report each statement that runs longer than
//! [`SLOW_STATEMENT`] as a `tracing` event at WARN, with the target
//! `sqlx::query`: its SQL text, the rows it returned and changed, and how long
//! it took. SQLx never reports a statement's bound values. The time is the wall
//! clock from the statement's start to its last row read, so it includes
//! waiting for a lock and for the caller to take the rows. Transactions SQLx
//! begins and commits itself are not reported. [`shape`] is what a log keeps
//! of the text. The backend's log of these reports is
//! `dure_control_plane::slow_statement_log`.

use std::time::Duration;

use sqlx::ConnectOptions;
use sqlx::sqlite::SqliteConnectOptions;

/// How long a statement runs before it is reported.
pub const SLOW_STATEMENT: Duration = Duration::from_millis(50);
/// How much of a statement's shape is kept, in bytes.
const MAX_SHAPE_BYTES: usize = 2_000;

/// `options` with the slow-statement report on and every other statement
/// report off.
pub fn connect_options(options: SqliteConnectOptions) -> SqliteConnectOptions {
    options
        .log_statements(log::LevelFilter::Off)
        .log_slow_statements(log::LevelFilter::Warn, SLOW_STATEMENT)
}

/// `sql` with its comments left out, every string and number literal replaced
/// by `?`, quoted names and numbered placeholders kept, and runs of white
/// space made one space; at most about [`MAX_SHAPE_BYTES`] bytes. No value
/// written into the text survives it.
pub fn shape(sql: &str) -> String {
    let mut shape = String::new();
    let mut characters = sql.chars().peekable();
    while let Some(character) = characters.next() {
        if shape.len() >= MAX_SHAPE_BYTES {
            break;
        }
        match character {
            '-' if characters.next_if_eq(&'-').is_some() => {
                while characters.next_if(|next| *next != '\n').is_some() {}
                separate(&mut shape);
            }
            '/' if characters.next_if_eq(&'*').is_some() => {
                let mut last = None;
                for inside in characters.by_ref() {
                    if last == Some('*') && inside == '/' {
                        break;
                    }
                    last = Some(inside);
                }
                separate(&mut shape);
            }
            '\'' => {
                skip_quoted(&mut characters, '\'', None);
                shape.push('?');
            }
            '"' | '`' | '[' => {
                let close = if character == '[' { ']' } else { character };
                shape.push(character);
                skip_quoted(&mut characters, close, Some(&mut shape));
                shape.push(close);
            }
            digit if digit.is_ascii_digit() => {
                let numbers_a_placeholder = shape.ends_with('?');
                let in_a_name = shape
                    .chars()
                    .last()
                    .is_some_and(|last| last.is_alphanumeric() || last == '_');
                if numbers_a_placeholder || in_a_name {
                    shape.push(digit);
                    continue;
                }
                while characters
                    .next_if(|next| next.is_ascii_alphanumeric() || *next == '.')
                    .is_some()
                {}
                shape.push('?');
            }
            space if space.is_whitespace() => separate(&mut shape),
            other => shape.push(other),
        }
    }
    shape.trim_end().to_owned()
}

/// Consumes a quoted run up to its closing `close`, which a doubled `close`
/// escapes, keeping what it held in `kept` when given.
fn skip_quoted(
    characters: &mut std::iter::Peekable<std::str::Chars<'_>>,
    close: char,
    mut kept: Option<&mut String>,
) {
    while let Some(inside) = characters.next() {
        if inside == close {
            if close == ']' || characters.next_if_eq(&close).is_none() {
                return;
            }
            if let Some(kept) = kept.as_deref_mut() {
                kept.push(close);
            }
        }
        if let Some(kept) = kept.as_deref_mut() {
            kept.push(inside);
        }
    }
}

fn separate(shape: &mut String) {
    if !shape.is_empty() && !shape.ends_with(' ') {
        shape.push(' ');
    }
}

#[cfg(test)]
mod tests;
