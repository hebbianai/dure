import { readFileSync } from "node:fs";
import { LIBRARY_PARTS, testsInPart, workflowPrefixes } from "./lib/control-plane-tests.mjs";
import { describe, expect, it } from "vitest";
import { buildSteps, runWindows, sliceOf, sortPrograms, testCommands, windowsCommands } from "./app-core-tests.mjs";

const { scripts } = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));

describe("app core test slices", () => {
  it("are together every test, each once and in the program's order", () => {
    const programs = [
      { path: "a", names: ["a1", "a2", "a3", "a4", "a5"] },
      { path: "b", names: [] },
      { path: "c", names: ["c1", "c2"] },
    ];
    for (const count of [1, 2, 3, 4, 9]) {
      const slices = Array.from({ length: count }, (_, index) => sliceOf(programs, index + 1, count));
      for (const [at, { path, names }] of programs.entries()) {
        const taken = slices.flatMap((slice) => slice[at].names);
        expect(taken.toSorted(), `${path} in ${count}`).toEqual(names);
        expect(slices.every((slice) => slice[at].path === path)).toBe(true);
      }
      const sizes = slices.map((slice) => slice.flatMap(({ names }) => names).length);
      expect(Math.max(...sizes) - Math.min(...sizes), `in ${count}`).toBeLessThanOrEqual(1);
    }
  });
});

describe("app core test programs", () => {
  it("come from the package scripts, whose doc tests Cargo runs while it builds", () => {
    const steps = (set) => testCommands(scripts, set).map(buildSteps);
    const build = ["--no-run", "--message-format", "json-render-diagnostics"];
    for (const part of ["service", "workflow"]) {
      expect(steps(part)).toEqual([
        { programs: ["test", "--locked", "--manifest-path", "crates/dure-app/Cargo.toml", "-p", "dure-control-plane", "--lib", "--features", `test-${part}`, ...build] },
      ]);
    }
    const [programs, docs] = steps("programs");
    // The shell's quotes are no part of the argument.
    expect(programs.programs.slice(-7)).toEqual(["dev", "--bins", "--test", "*", ...build]);
    expect(programs.docs).toBeUndefined();
    expect(docs.programs).toBeUndefined();
    expect(docs.docs.at(-1)).toBe("--doc");
    // A command that selects no target tests the documentation too.
    for (const step of steps("workspace")) expect(step.docs).toEqual([...step.programs.slice(0, -build.length), "--doc"]);
  });

  it("refuse a script that filters tests or runs something else, which a slice would drop", () => {
    const commands = (script) => () => testCommands({ "app:verify:x": script }, "x");
    expect(commands("cargo test -p a -- --skip slow")).toThrow("whole programs");
    expect(commands("cargo test -p a && pnpm other")).toThrow("whole programs");
    expect(() => testCommands({}, "x")).toThrow("package.json has no app:verify:x");
  });

  it("are run where their package is, and the ones they start only come along", () => {
    const program = (executable, test, manifest_path = "/r/a/Cargo.toml") => ({ executable, manifest_path, profile: { test } });
    const built = [program("/t/deps/z-1", true), program("/t/backend", false), program("/t/deps/b-2", true, "/r/b/Cargo.toml"), program("/t/backend", false)];
    expect(sortPrograms(built)).toEqual({
      tests: [{ path: "/t/deps/b-2", directory: "/r/b" }, { path: "/t/deps/z-1", directory: "/r/a" }],
      started: ["/t/backend"],
    });
  });
});

describe("control plane library parts", () => {
  it("runs each shared, marked and unmarked test once, including a new module and nested ignores", () => {
    const shared = ["service::unit", "workflow_tests::future::test", "workflow_tests::agent_recovery_tests_more::test"];
    const service = ["workflow_tests::project_move_tests::source_busy::test"];
    const workflow = ["workflow_tests::agent_recovery_tests::nested::ignored", "workflow_tests::agent_manager_move_tests::test"];
    const lists = { service: [...service, ...shared], workflow: [...workflow, ...shared] };
    expect(LIBRARY_PARTS.flatMap((part) => testsInPart(lists[part], part))).toEqual([...service, ...shared, ...workflow]);
    expect(testsInPart([workflow[0]], "workflow")).toEqual([workflow[0]]);
    expect(workflowPrefixes()).toContain("workflow_tests::new_agent_tests::");
  });

  it("keeps Windows partitions, packages and name filters, and runs programs only once", () => {
    const packages = ["dure-control-plane", "dure-provider-runtime", "dure-provider-profile", "dure-provider-adapter", "dure-phone-hub", "dure-app"];
    const args = ["--partition", "slice:1/3", "a_test"];
    const [first, second] = windowsCommands(["--lib", "--bins", ...args]);
    expect(first).toEqual(["nextest", "run", "--locked", "--manifest-path", "crates/dure-app/Cargo.toml",
      ...packages.flatMap((name) => ["-p", name]), "--features", "dure-control-plane/test-service", "--lib", "--bins", ...args]);
    expect(second.slice(0, -args.length)).toEqual(["nextest", "run", "--locked", "--manifest-path", "crates/dure-app/Cargo.toml",
      "-p", "dure-control-plane", "--lib", "--features", "test-workflow", "-E", `test(/^(?:${workflowPrefixes().join("|")})/)`]);
    expect(second.slice(-args.length)).toEqual(args);
    const programs = ["--cargo-profile", "dev", "--test", "*"];
    expect(windowsCommands(programs)).toEqual([[...first.slice(0, first.indexOf("--features")), ...programs]]);
    expect(scripts["app:windows:test"]).toContain("--example fixture_script && node scripts/app-core-tests.mjs windows");
  });

  it("keeps every Windows filterset inside the second part, even when no test matches", () => {
    const scope = `test(/^(?:${workflowPrefixes().join("|")})/)`;
    for (const flag of [["-E", "none()"], ["--filterset", "none()"], ["--filterset=none()"], ["-Enone()"]]) {
      const [first, second] = windowsCommands(["--lib", ...flag, "-E", "test(foo) | test(bar)", "--", "name"]);
      expect(first.slice(-flag.length - 4)).toEqual([...flag, "-E", "test(foo) | test(bar)", "--", "name"]);
      expect(second.slice(second.indexOf("-E"))).toEqual(["-E", `${scope} & ((none()) | (test(foo) | test(bar)))`, "--", "name"]);
    }
  });

  it("reports both Windows results and fails on a failed part or no match anywhere", () => {
    const calls = [];
    expect(() => runWindows(["--lib"], (args) => {
      calls.push(args);
      if (calls.length === 1) throw new Error("first part failed");
    })).toThrow("first part failed");
    expect(calls).toEqual(windowsCommands(["--lib"]));
    const noMatch = () => { throw Object.assign(new Error("empty"), { status: 4 }); };
    expect(() => runWindows(["missing"], noMatch)).toThrow("No backend tests matched");
    expect(() => runWindows(["name"], (args) => {
      if (args.includes("test-workflow")) noMatch();
    })).not.toThrow();
  });
});
