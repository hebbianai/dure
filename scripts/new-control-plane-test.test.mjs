import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempDisposableSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { expect, onTestFinished, test } from "vitest";

const script = resolve("scripts/new-control-plane-test.mjs");

function checkout() {
  const temp = mkdtempDisposableSync(join(tmpdir(), "dure-test-program-"));
  onTestFinished(() => temp.remove());
  const crate = join(temp.path, "crates/dure-app/control-plane");
  mkdirSync(join(crate, "src"), { recursive: true });
  mkdirSync(join(crate, "tests"));
  return {
    run: (...args) => spawnSync(process.execPath, [script, ...args], { cwd: temp.path, encoding: "utf8" }),
    write: (file, contents) => writeFileSync(join(crate, file), contents),
    read: (file) => readFileSync(join(crate, file), "utf8"),
  };
}

test("wires a leaf once and appends cases without rewriting the program", () => {
  const { write, read, run } = checkout();
  const source = "pub(crate) fn now() -> i64 { 1 }\n";
  write("src/lib.rs", "mod clock;");
  write("src/clock.rs", source);
  const result = run("clock", "time_increases");
  expect(result.status).toBe(0);
  expect(result.stdout).toContain("--profile dev --test clock");
  const first = read("tests/clock.rs");
  expect(first).toContain('#[path = "../src/clock.rs"]\nmod clock;');
  expect(first).toContain("#[test]\nfn time_increases()");
  expect(run("clock", "counts_sleep").status).toBe(0);
  const both = read("tests/clock.rs");
  expect(both.startsWith(first)).toBe(true);
  expect(both.match(/mod clock;/g)).toHaveLength(1);
  expect(both).toContain("fn counts_sleep()");
  expect(read("src/clock.rs")).toBe(source);
});

test("workflow cases reuse the disposable hub fixture", () => {
  const { read, run } = checkout();
  const result = run("workflow_recovery", "starts_again");
  expect(result.status).toBe(0);
  expect(result.stdout).toContain("--profile dev --test workflow_recovery");
  const instructions = readFileSync("CONTRIBUTING.md", "utf8");
  expect(instructions).toContain("cargo build --locked --manifest-path crates/dure-app/Cargo.toml -p dure-control-plane --example fixture_script");
  expect(result.stdout.includes("build the fixture_script example")).toBe(process.platform === "win32");
  expect(run("workflow_recovery", "retains_state").status).toBe(0);
  const program = read("tests/workflow_recovery.rs");
  expect(program.match(/support\/workflow.rs/g)).toHaveLength(1);
  expect(program.match(/served_hub::with_hub/g)).toHaveLength(2);
  expect(program.match(/todo!/g)).toHaveLength(2);
});

test("respects hand-written targets and leaves live services and existing tests in the library", () => {
  const { write, read, run } = checkout();
  write("tests/workflow_orders.rs", "mod orders;");
  expect(run("workflow_orders", "sends_once").status).toBe(0);
  expect(read("tests/workflow_orders.rs")).toMatch(/^mod orders;\n\n#\[test\]\nfn sends_once/);
  expect(read("tests/workflow_orders.rs")).not.toContain("served_hub");
  write("src/lib.rs", "mod service;\nmod nested;\nmod inline;");
  for (const [area, source] of [
    ["service", "use crate::ServiceState;"],
    ["nested", "#[cfg(test)]\nmod tests;"],
    ["inline", "#[test]\nfn runs() {}"],
  ]) {
    write(`src/${area}.rs`, source);
    expect(run(area, "returns_result").status).toBe(0);
    expect(read(`tests/${area}.rs`)).not.toContain("../src");
  }
});

test("leaves platform selection to the library", () => {
  const { write, read, run } = checkout();
  write("src/lib.rs", '#[cfg(unix)]\nmod process;\n#[cfg(windows)]\n#[path = "windows.rs"]\nmod process;');
  write("src/process.rs", "use std::os::unix::fs::PermissionsExt;");
  expect(run("process", "checks_identity").status).toBe(0);
  expect(read("tests/process.rs")).not.toContain("../src");
});

test("refuses invalid arguments, path traversal and duplicate cases without writing", () => {
  const { write, read, run } = checkout();
  const existing = "#[tokio::test]\nasync fn speaks() {}\n";
  write("src/lib.rs", existing);
  write("tests/chat.rs", existing);
  for (const args of [[], ["../src/lib", "attempt"], ["chat", "a-b"], ["chat", "match"], ["chat", "speaks"], ["chat", "one", "two"]]) {
    expect(run(...args).status).toBe(1);
  }
  expect(read("src/lib.rs")).toBe(existing);
  expect(read("tests/chat.rs")).toBe(existing);
});
