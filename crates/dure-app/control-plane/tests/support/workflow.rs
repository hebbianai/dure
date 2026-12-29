// Include at the test crate root so the shared fixture and its tests keep their paths.
#[path = "../../src/fixture_executable.rs"]
pub mod fixture_executable;
#[path = "../../../provider-runtime/src/fixture_files.rs"]
pub mod fixture_files;
#[path = "served_hub.rs"]
pub mod served_hub;
