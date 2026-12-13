import { describe, expect, it } from "vitest";
import { declaredModules } from "./rust-module-conditions.mjs";

describe("declared Rust modules", () => {
  it("reads the conditions and the path of a declaration, however it is written", () => {
    const source = `
mod plain;
#[cfg(target_os = "macos")]
#[path = "presence_macos.rs"]
mod system;
#[cfg(windows)]
#[allow(
    dead_code,
    reason = "read in a [test] only"
)]
pub(crate) mod spans_lines;
#[cfg(
    all(test, target_os = "macos")
)]
// Why it exists.
/// What it does.
mod commented;

#[cfg(windows)] // trailing
mod trailing;
#[cfg(windows)]
fn other() {}
mod after_other;
pub mod inline {
    #[cfg(unix)]
    mod nested;
}
`;
    expect(declaredModules(source)).toEqual([
      { name: "plain", inline: false, path: null, conditions: "" },
      { name: "system", inline: false, path: "presence_macos.rs", conditions: 'cfg(target_os = "macos")' },
      { name: "spans_lines", inline: false, path: null, conditions: "cfg(windows)" },
      { name: "commented", inline: false, path: null, conditions: 'cfg( all(test, target_os = "macos") )' },
      { name: "trailing", inline: false, path: null, conditions: "cfg(windows)" },
      { name: "after_other", inline: false, path: null, conditions: "" },
      { name: "inline", inline: true, path: null, conditions: "" },
      { name: "nested", inline: false, path: null, conditions: "cfg(unix)" },
    ]);
  });
});
