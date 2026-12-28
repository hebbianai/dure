// Compile the private reader with its fixtures in a separate test program.
// The nested module keeps the library's test names for existing filters.
#[path = "../src/provider_login_observation.rs"]
mod observation;

mod provider_login_observation {
    mod tests;
}
