import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { afterEach, expect, test, vi } from "vitest";
import { withoutLocalGitOverrides } from "./git-environment.mjs";
import { fixtureGitArguments } from "./git-test-fixture.mjs";
import { refusalGrowthViolations, refusalInventory } from "./refusal-inventory.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

function repository(files) {
  const root = mkdtempSync(join(tmpdir(), "refusals-"));
  roots.push(root);
  function git(...args) {
    return execFileSync("git", fixtureGitArguments(...args), {
      cwd: root, encoding: "utf8", env: withoutLocalGitOverrides(),
    }).trim();
  }
  git("init", "-q");
  for (const [file, source] of Object.entries(files)) {
    mkdirSync(dirname(join(root, file)), { recursive: true });
    writeFileSync(join(root, file), source);
  }
  git("add", ".");
  function commit() {
    git("-c", "user.name=Fixture", "-c", "user.email=test@example.org", "commit", "-qam", "snapshot");
    return git("rev-parse", "HEAD");
  }
  return { root, git, commit, base: commit() };
}

test("an empty search with diagnostic output is valid, a failed Git command still fails", () => {
  const { root, base } = repository({ "src/event.ts": "export {};" });
  // Like a warning about an unreadable global attributes file, tracing
  // writes to stderr even when git grep simply found no matches.
  vi.stubEnv("GIT_TRACE", "1");
  try {
    expect(refusalGrowthViolations(root, base)).toEqual([]);
    expect(() => refusalInventory(root, "a".repeat(40))).toThrow();
  } finally {
    vi.unstubAllEnvs();
  }
});

test("reports each reason once with its producers, leaving consumers and tests out", () => {
  const { root, base } = repository({
    "crates/dure-app/server/src/call.rs": [
      'return Err("catalog_changed".into());',
      'let x = f().ok_or_else(|| "catalog_changed".to_string())?;',
      'Self::Busy => "session_writer_conflict",',
      'EngineError::after("page_changed")',
      '#[cfg(test)]',
      'mod tests {',
      '  return Err("example_unavailable");',
      '}',
      '#[cfg(all(test, unix))]',
      'mod unix_tests {',
      '  return Err("example_expired");',
      '}',
      'f().map_err(|_| "binding_stale")?',
    ].join("\n"),
    "cli/lib/send.mjs": 'const SEND_UNAVAILABLE =\n  "send_unavailable";',
    "src/panel.tsx": [
      'if (code === "read_unavailable") return;',
      'case "reply_unknown":',
      '// fail("ignored_changed");',
      '/*',
      'fail("example_changed");',
      '*/',
      'const CHANGE_EVENT = "color_changed";',
      'return { kind: "window_changed" };',
      'throw new Error("target_ambiguous");',
    ].join("\n"),
    "mobile/src/main.ts": 'return { code: "send_unconfirmed" };',
    "src/a.test.ts": 'fail("example_invalid");',
    "hmux/crates/runtime/src/tests/a.rs": 'Err("bad_untrusted")',
    "scripts/fixture.mjs": 'fail("fixture_invalid");',
  });
  const rows = refusalInventory(root);
  expect(rows).toEqual(refusalInventory(root, base));
  expect(rows.map(({ code, kind }) => [code, kind])).toEqual([
    ["binding_stale", "changed"],
    ["catalog_changed", "changed"],
    ["page_changed", "outcome"],
    ["send_unavailable", "unchecked"],
    ["send_unconfirmed", "outcome"],
    ["session_writer_conflict", "harm"],
    ["target_ambiguous", "ambiguous"],
  ]);
  expect(rows[0].sites[0]).toMatch(/call.rs:13$/);
  expect(rows[1].sites).toHaveLength(2);
});

test("a display alias for a wire code leaves the ceiling alone", () => {
  const file = "src-tauri/src/message.rs";
  const source = [
    'Err(storage("request_invalid", "expected a number"))',
    'Self::Missing(_) => "account_unavailable",',
    'f().ok_or_else(|| retry("lookup_unavailable"))?',
  ].join("\n");
  const { root, base } = repository({
    [file]: source,
    "cli/lib/report.mjs": 'error.code = "report_invalid";',
  });
  writeFileSync(join(root, file), source +
    '\nSome("account_unavailable") => UiError::show("remote_account_unavailable"),');
  expect(refusalInventory(root).map(({ code }) => code)).toEqual([
    "account_unavailable", "lookup_unavailable", "report_invalid", "request_invalid",
  ]);
  expect(refusalGrowthViolations(root, base)).toEqual([]);
});

test("local ranking changes only the order, ignoring codes outside the product", () => {
  // Exercise a report larger than a pipe buffer.
  const many = Array.from({ length: 1200 }, (_, i) => 'fail("item_' + i + '_stale");').join("\n");
  const { root } = repository({
    "cli/lib/send.mjs": 'fail("a_unknown");\nfail("b_changed");\nfail("c_unknown");\n' + many,
  });
  const text = execFileSync(process.execPath, [
    join(import.meta.dirname, "../check-architecture-fitness.mjs"), "--print-refusals", "--seen-first",
  ], {
    cwd: root, env: withoutLocalGitOverrides(), encoding: "utf8",
    input: "# private sample\n5 2 c_unknown\n4 3 unseen_invalid\nb_changed\nb_changed\n",
  });
  const [a, b, c, ...rest] = refusalInventory(root);
  expect(rest).toHaveLength(1200);
  expect(JSON.parse(text)).toEqual([c, b, a, ...rest]);
});

test("a removal lowers the ceiling and a rename cannot hide an unexplained new stop", () => {
  const file = "src/call.ts";
  const old = 'fail("old_changed");';
  const replacement = 'fail("new_untrusted");';
  const named = '// Refusal harm (access): the server key differs from the key the user trusted\n' + replacement;
  const { root, base, commit } = repository({ [file]: old });
  const update = (source) => writeFileSync(join(root, file), source);
  update(replacement);
  expect(refusalGrowthViolations(root, base)).toEqual([expect.stringContaining("new_untrusted")]);
  update(named);
  expect(refusalGrowthViolations(root, base)).toEqual([]);
  const explained = commit();
  update(replacement);
  expect(refusalGrowthViolations(root, explained)).toHaveLength(1);
  update("");
  expect(refusalGrowthViolations(root, explained)).toEqual([]);
  const reduced = commit();
  update(named);
  expect(refusalGrowthViolations(root, reduced)).toEqual([expect.stringContaining("grew from 0 to 1")]);
});

test("moving an existing source preserves its codes and ignores untracked files", () => {
  const { root, base, git } = repository({ "src/file.ts": 'fail("old_stale");' });
  renameSync(join(root, "src/file.ts"), join(root, "src/new file.ts"));
  git("add", "-A");
  writeFileSync(join(root, "src/other.ts"), 'fail("new_stale");');
  expect(refusalGrowthViolations(root, base)).toEqual([]);
});

test("the printed line clears just the reported false match, even at the ceiling", () => {
  const file = "src/event.ts";
  const { root, base } = repository({ [file]: "export {};\n" });
  const update = (source) => writeFileSync(join(root, file), source);
  const event = 'return { reason: "color_changed" };';
  const explained = "// Refusal harm (data): a local edit would be lost";
  for (const prefix of ["", explained]) {
    update([prefix, event].join("\n"));
    const report = refusalGrowthViolations(root, base).join("\n");
    expect(report).toContain("src/event.ts:2");
    expect(report).toContain("directly above");
    const hint = report.split("\n").find((line) => line.startsWith("// Not a refusal"));
    expect(hint).toBe("// Not a refusal: color_changed");
    update([prefix, hint, event].join("\n"));
    expect(refusalGrowthViolations(root, base)).toEqual([]);
  }
  update(["// Not a refusal: color_changed", event, 'fail("color_changed");'].join("\n"));
  expect(refusalInventory(root)[0].sites).toEqual(["src/event.ts:3"]);
});

test("a note must match the code on the very next line, including wrapped calls", () => {
  const file = "crates/app/src/events.rs";
  const { root, base } = repository({ [file]: 'Err("old_unavailable")' });
  const check = (note) => {
    writeFileSync(join(root, file), ['value.ok_or_else(||', note, '    "new_unavailable"', ')'].join("\n"));
    return refusalGrowthViolations(root, base);
  };
  expect(check("  // Not a refusal: new_unavailable")).toEqual([]);
  for (const note of ["// Not a refusal", "// Not a refusal: other_unavailable",
    "// Not a refusal: new_unavailable\n// unrelated"]) {
    const failures = check(note);
    expect(failures).toEqual([expect.stringContaining("// Not a refusal: new_unavailable")]);
  }
});
