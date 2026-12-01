/// Whether a value may be handed to git as a revision.
///
/// Hexadecimal and nothing else. That single property is what makes a
/// caller-supplied revision admissible at all: hex cannot begin with `-`, so it
/// cannot become a flag; it cannot contain a `/` or a `..`, so it cannot become
/// a path or a range; and it cannot name a branch, so it cannot reach a ref
/// whose own name is hostile. The length bounds match git's own — four is the
/// shortest abbreviation git will resolve, forty is a full SHA-1.
#[must_use]
pub fn is_argv_safe_sha(revision: &str) -> bool {
    (4..=40).contains(&revision.len())
        && revision
            .chars()
            .all(|character| character.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::is_argv_safe_sha;

    #[test]
    fn a_short_or_full_hexadecimal_sha_is_admitted() {
        for candidate in ["abcd", "46df682", "DEADBEEF", &"a".repeat(40)] {
            assert!(is_argv_safe_sha(candidate), "{candidate} was refused");
        }
    }

    /// Flags, ranges, paths and ref names are what a non-hex value could
    /// become on argv. None of them is admitted.
    #[test]
    fn anything_that_could_be_a_flag_a_range_a_path_or_a_ref_is_refused() {
        for candidate in [
            "",
            "abc",
            "--output=/tmp/x",
            "-abcd",
            "HEAD",
            "main..HEAD",
            "abcd..ef01",
            "refs/heads/main",
            "abcd^{commit}",
            " abcd",
            "ａｂｃｄ",
            &"a".repeat(41),
        ] {
            assert!(!is_argv_safe_sha(candidate), "{candidate:?} was admitted");
        }
    }
}
