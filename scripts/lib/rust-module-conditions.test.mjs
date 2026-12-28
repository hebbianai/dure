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
    #[path = "elsewhere"]
    mod deeper {
        mod deepest;
    }
}
mod after_inline;
`;
    const modules = declaredModules(source).map(({ within, ...module }) => ({ ...module, within: within.map(({ name }) => name) }));
    expect(modules).toEqual([
      { name: "plain", inline: false, path: null, conditions: "", within: [] },
      { name: "system", inline: false, path: "presence_macos.rs", conditions: 'cfg(target_os = "macos")', within: [] },
      { name: "spans_lines", inline: false, path: null, conditions: "cfg(windows)", within: [] },
      { name: "commented", inline: false, path: null, conditions: 'cfg( all(test, target_os = "macos") )', within: [] },
      { name: "trailing", inline: false, path: null, conditions: "cfg(windows)", within: [] },
      { name: "after_other", inline: false, path: null, conditions: "", within: [] },
      { name: "inline", inline: true, path: null, conditions: "", within: [] },
      { name: "nested", inline: false, path: null, conditions: "cfg(unix)", within: ["inline"] },
      { name: "deeper", inline: true, path: "elsewhere", conditions: "", within: ["inline"] },
      { name: "deepest", inline: false, path: null, conditions: "", within: ["inline", "deeper"] },
      { name: "after_inline", inline: false, path: null, conditions: "", within: [] },
    ]);
  });
});
