import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { buildSteps, builtPrograms, listedTests, sliceOf, testCommands } from "./app-core-tests.mjs";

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

  it("read a program's tests, the ignored ones too, and no benchmark", () => {
    expect(listedTests("module::a_test: test\nmodule::a_bench: bench\n\n2 tests, 1 benchmark\nlast: test\n")).toEqual(["module::a_test", "last"]);
  });
});

describe("app core test programs", () => {
  it("come from the package scripts, whose doc tests Cargo runs while it builds", () => {
    const steps = (set) => testCommands(scripts, set).map(buildSteps);
    const build = ["--no-run", "--message-format", "json-render-diagnostics"];
    expect(steps("library")).toEqual([
      { programs: ["test", "--locked", "--manifest-path", "crates/dure-app/Cargo.toml", "-p", "dure-control-plane", "--lib", ...build] },
    ]);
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

  it("are the test programs and the programs those start, not Cargo's own", () => {
    const artifact = (executable, test, manifest = "/r/a/Cargo.toml") =>
      JSON.stringify({ reason: "compiler-artifact", executable, manifest_path: manifest, profile: { test } });
    const messages = [
      artifact("/t/deps/z-1", true),
      artifact(null, false),
      JSON.stringify({ reason: "build-script-executed", out_dir: "/t/out" }),
      artifact("/t/backend", false),
      artifact("/t/deps/b-2", true, "/r/b/Cargo.toml"),
      JSON.stringify({ reason: "build-finished", success: true }),
      "",
    ].join("\n");
    expect(builtPrograms(messages)).toEqual({
      tests: [{ path: "/t/deps/b-2", directory: "/r/b" }, { path: "/t/deps/z-1", directory: "/r/a" }],
      started: ["/t/backend"],
    });
  });
});
