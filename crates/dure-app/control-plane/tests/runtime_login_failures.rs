// Compile runtime_login_failures with its unit tests in a separate test program (#3323).
// The nested module keeps the library's test names for existing filters.
#[path = "../../provider-runtime/src/runtime_login_failures.rs"]
#[allow(
    dead_code,
    reason = "the library uses the parts these tests don't read"
)]
mod failures;

mod runtime_login_failures {
    mod tests;
}
