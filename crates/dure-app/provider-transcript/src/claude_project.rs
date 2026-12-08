//! The folder Claude keeps one project's conversations in.

/// The longest key Claude uses as it is.
const MAX_PLAIN_KEY_LENGTH: usize = 200;

/// The name of the folder under `projects` that holds the conversations
/// started in `path`, as Claude itself derives it (Claude Agent SDK 0.3.234,
/// Claude Code 2.1.337): every UTF-16 unit that is not an ASCII letter or digit
/// becomes `-`, and a key above 200 units is cut there and gains the base-36
/// absolute value of the path's signed 32-bit hash.
#[must_use]
pub fn claude_project_key(path: &str) -> String {
    let mut hash = 0_i32;
    let mut key = String::new();
    for unit in path.encode_utf16() {
        hash = hash.wrapping_mul(31).wrapping_add(i32::from(unit));
        key.push(
            u8::try_from(unit)
                .ok()
                .filter(u8::is_ascii_alphanumeric)
                .map_or('-', char::from),
        );
    }
    if key.len() > MAX_PLAIN_KEY_LENGTH {
        key.truncate(MAX_PLAIN_KEY_LENGTH);
        key.push('-');
        key.push_str(&base_36(hash.unsigned_abs()));
    }
    key
}

fn base_36(mut value: u32) -> String {
    let mut digits = Vec::new();
    loop {
        digits.extend(char::from_digit(value % 36, 36));
        value /= 36;
        if value == 0 {
            break;
        }
    }
    digits.iter().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::claude_project_key;

    #[test]
    fn keys_match_claudes_own_for_symbols_unicode_and_long_paths() {
        assert_eq!(claude_project_key("/srv/my_app v2.0"), "-srv-my-app-v2-0");
        assert_eq!(claude_project_key("/project/🧠"), "-project---");
        assert_eq!(
            claude_project_key(&format!("/{}", "a".repeat(201))),
            format!("-{}-85qkr6", "a".repeat(199))
        );
    }
}
