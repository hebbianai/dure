//! The team store's list of its steps (`store-steps.sql`, #2774): each entry
//! of the file's migrations is one step.

#[path = "../../../sqlite/tests/support/store_steps.rs"]
mod store_steps;

#[test]
fn store_steps_lists_what_every_step_runs() {
    let mut steps = store_steps::StoreSteps::new(None);
    for (from, sql) in (0..).zip(crate::file::MIGRATIONS) {
        steps.step(from, from + 1, None, &[*sql]);
    }
    steps.check();
}
