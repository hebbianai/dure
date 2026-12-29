#[path = "../src/activity.rs"]
mod activity;

// Compile the private reader with its tests in a separate test program (#3323).
// The nested module keeps the library's test names for existing filters.
#[path = "../src/hmux_session_inspection.rs"]
#[allow(
    dead_code,
    reason = "the library uses the parts these tests don't read"
)]
mod inspection;

mod hmux_session_inspection {
    mod tests;
}
