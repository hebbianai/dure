import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { createRequire } from "node:module";
import { afterEach, describe, expect, test } from "vitest";
import {
  evaluateArchitectureFitness,
  godFileGrowthViolations,
  GOD_FILE_RATCHET_MINIMUM_REDUCTION,
  planArchitectureRatchet,
  scanArchitecture,
} from "./lib/architecture-fitness.mjs";

const temporaryDirectories = [];
const DEFAULT_ADVICE =
  "move the added responsibility into its own module beside its callers (the count is one more than wc -l; see CONTRIBUTING.md#architecture-fitness)";
const RATCHET_SCRIPT = path.resolve(
  "scripts/ratchet-architecture-fitness.mjs",
);

function temporaryDirectory() {
  const directory = fs.mkdtempSync(
    path.join(os.tmpdir(), "architecture-fitness-"),
  );
  temporaryDirectories.push(directory);
  return directory;
}

function write(root, filename, content) {
  const pathname = path.join(root, filename);
  fs.mkdirSync(path.dirname(pathname), { recursive: true });
  fs.writeFileSync(pathname, content);
}

function baseline(root) {
  return { schemaVersion: 1, ...scanArchitecture(root) };
}

afterEach(() => {
  for (const directory of temporaryDirectories.splice(0)) {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

describe("architecture fitness baseline", () => {
  test("permits existing debt but rejects a new direct Tauri invoke file", () => {
    const root = temporaryDirectory();
    write(
      root,
      "src/existing.ts",
      'import { invoke } from "@tauri-apps/api/core";\ninvoke("existing");\n',
    );
    const committed = baseline(root);
    expect(evaluateArchitectureFitness(root, committed)).toEqual([]);

    write(
      root,
      "src/newFeature.ts",
      'import { invoke } from "@tauri-apps/api/core";\ninvoke("new");\n',
    );
    expect(evaluateArchitectureFitness(root, committed)).toContain(
      "directTauriInvoke: src/newFeature.ts has 1 site(s), baseline allows 0",
    );
  });

  test("rejects growth in concrete provider and runtime branches", () => {
    const root = temporaryDirectory();
    write(root, "src/feature.ts", "export const clean = true;\n");
    const committed = baseline(root);
    write(
      root,
      "src/feature.ts",
      [
        'if (provider === "fixture") throw new Error();',
        'if (agent.sessionKind === "fixture") throw new Error();',
      ].join("\n"),
    );
    const violations = evaluateArchitectureFitness(root, committed);
    expect(violations).toContain(
      "concreteProviderBranch: src/feature.ts has 1 site(s), baseline allows 0",
    );
    expect(violations).toContain(
      "concreteRuntimeBranch: src/feature.ts has 1 site(s), baseline allows 0",
    );
  });

  test("permits an existing god file at its baseline but rejects growth", () => {
    const root = temporaryDirectory();
    const lines = Array.from({ length: 950 }, (_, i) => `export const v${i} = ${i};`);
    write(root, "src/bigFeature.ts", `${lines.join("\n")}\n`);
    const committed = baseline(root);
    expect(evaluateArchitectureFitness(root, committed)).toEqual([]);

    write(root, "src/bigFeature.ts", `${lines.join("\n")}\nexport const grown = true;\n`);
    expect(evaluateArchitectureFitness(root, committed)).toContain(
      `godFileLines: src/bigFeature.ts has 952 line(s), baseline allows 951 — ${DEFAULT_ADVICE}`,
    );
  });

  test("rejects a brand-new file over the god-file threshold", () => {
    const root = temporaryDirectory();
    write(root, "src/small.ts", "export const ok = true;\n");
    const committed = baseline(root);
    const lines = Array.from({ length: 950 }, (_, i) => `export const v${i} = ${i};`);
    write(root, "src/newGod.ts", `${lines.join("\n")}\n`);
    expect(evaluateArchitectureFitness(root, committed)).toContain(
      `godFileLines: src/newGod.ts has 951 line(s), baseline allows 0 — ${DEFAULT_ADVICE}`,
    );
  });

  test("permits god-file shrinkage below the ratchet hysteresis", () => {
    const root = temporaryDirectory();
    const lines = Array.from({ length: 950 }, (_, i) => `export const v${i} = ${i};`);
    write(root, "src/bigFeature.ts", `${lines.join("\n")}\n`);
    const committed = baseline(root);

    const retainedLines =
      lines.length - (GOD_FILE_RATCHET_MINIMUM_REDUCTION - 1);
    write(
      root,
      "src/bigFeature.ts",
      `${lines.slice(0, retainedLines).join("\n")}\n`,
    );
    expect(evaluateArchitectureFitness(root, committed)).toEqual([]);
    expect(planArchitectureRatchet(root, committed).changes).toEqual([]);
  });

  test("keeps ratcheting an explicit milestone instead of a shrink-time gate", () => {
    const root = temporaryDirectory();
    const lines = Array.from({ length: 950 }, (_, i) => `export const v${i} = ${i};`);
    write(root, "src/bigFeature.ts", `${lines.join("\n")}\n`);
    const committed = baseline(root);

    const retainedLines =
      lines.length - GOD_FILE_RATCHET_MINIMUM_REDUCTION;
    write(
      root,
      "src/bigFeature.ts",
      `${lines.slice(0, retainedLines).join("\n")}\n`,
    );
    expect(evaluateArchitectureFitness(root, committed)).toEqual([]);

    const plan = planArchitectureRatchet(root, committed);
    expect(plan.changes).toEqual([
      {
        rule: "godFileLines",
        filename: "src/bigFeature.ts",
        previousAllowed: 951,
        nextAllowed: 926,
        count: 926,
      },
    ]);
    expect(evaluateArchitectureFitness(root, plan.baseline)).toEqual([]);
  });

  test("rejects god-file growth relative to the exact change base", () => {
    expect(
      godFileGrowthViolations(
        {
          "src/grew.ts": 952,
          "src/shrank.ts": 925,
        },
        {
          "src/grew.ts": 951,
          "src/shrank.ts": 950,
        },
      ),
    ).toEqual([
      `godFileGrowth: src/grew.ts grew from 951 to 952 line(s) in this change — ${DEFAULT_ADVICE}`,
    ]);
    expect(
      godFileGrowthViolations({ "src/newGod.ts": 901 }, {}),
    ).toEqual([
      `godFileGrowth: src/newGod.ts grew from 0 to 901 line(s) in this change — ${DEFAULT_ADVICE}`,
    ]);
  });

  test("names where the code of the two largest god files belongs", () => {
    expect(
      godFileGrowthViolations(
        { "cli/dure.mjs": 4912, "mobile/src/app.ts": 4979 },
        { "cli/dure.mjs": 4911, "mobile/src/app.ts": 4978 },
      ),
    ).toEqual([
      "godFileGrowth: cli/dure.mjs grew from 4911 to 4912 line(s) in this change — move the command into its own cli/lib/<name>-command.mjs module, as cli/lib/send-command.mjs is (the count is one more than wc -l; see CONTRIBUTING.md#architecture-fitness)",
      "godFileGrowth: mobile/src/app.ts grew from 4978 to 4979 line(s) in this change — move the view or flow into its own mobile/src/<name>.ts module, as mobile/src/censusView.ts is (the count is one more than wc -l; see CONTRIBUTING.md#architecture-fitness)",
    ]);
    for (const example of ["cli/lib/send-command.mjs", "mobile/src/censusView.ts"]) {
      expect(fs.existsSync(path.resolve(example))).toBe(true);
    }
  });

  test("links a section of the contributing guide that exists", () => {
    const guide = fs.readFileSync(path.resolve("CONTRIBUTING.md"), "utf8");
    expect(guide).toMatch(/^### Architecture fitness$/m);
  });

  test("a pure move is no growth: the base count carries over by basename", () => {
    // A folder relocation: src/lib/dock.ts in the base moved to workspace/.
    expect(
      godFileGrowthViolations(
        { "src/lib/workspace/dock.ts": 1227 },
        { "src/lib/dock.ts": 1227 },
      ),
    ).toEqual([]);
    // A move with real growth is still caught.
    expect(
      godFileGrowthViolations(
        { "src/lib/workspace/dock.ts": 1230 },
        { "src/lib/dock.ts": 1227 },
      ),
    ).toEqual([
      `godFileGrowth: src/lib/workspace/dock.ts grew from 1227 to 1230 line(s) in this change — ${DEFAULT_ADVICE}`,
    ]);
    // Several base files with the basename: the largest count carries over, and
    // only a count above it is growth.
    expect(
      godFileGrowthViolations(
        { "src/b/x.ts": 950 },
        { "src/a/x.ts": 940, "src/c/x.ts": 960 },
      ),
    ).toEqual([]);
  });

  test("removes a baseline entry after a meaningful reduction to 900 lines", () => {
    const root = temporaryDirectory();
    const lines = Array.from({ length: 950 }, (_, i) => `export const v${i} = ${i};`);
    write(root, "src/bigFeature.ts", `${lines.join("\n")}\n`);
    const committed = baseline(root);

    write(root, "src/bigFeature.ts", `${lines.slice(0, 899).join("\n")}\n`);
    const plan = planArchitectureRatchet(root, committed);
    expect(plan.changes).toEqual([
      {
        rule: "godFileLines",
        filename: "src/bigFeature.ts",
        previousAllowed: 951,
        nextAllowed: null,
        count: 900,
      },
    ]);
    expect(plan.baseline.godFileLines).toEqual({});
    expect(evaluateArchitectureFitness(root, plan.baseline)).toEqual([]);
  });

  test("retains a 901-line file as explicit debt after ratcheting", () => {
    const root = temporaryDirectory();
    const lines = Array.from({ length: 950 }, (_, i) => `export const v${i} = ${i};`);
    write(root, "src/bigFeature.ts", `${lines.join("\n")}\n`);
    const committed = baseline(root);

    write(root, "src/bigFeature.ts", `${lines.slice(0, 900).join("\n")}\n`);
    const plan = planArchitectureRatchet(root, committed);
    expect(plan.changes[0]).toEqual({
      rule: "godFileLines",
      filename: "src/bigFeature.ts",
      previousAllowed: 951,
      nextAllowed: 901,
      count: 901,
    });
    expect(plan.baseline.godFileLines).toEqual({
      "src/bigFeature.ts": 901,
    });
  });

  test("removes the baseline entry when a tracked file is deleted", () => {
    const root = temporaryDirectory();
    const lines = Array.from({ length: 950 }, (_, i) => `export const v${i} = ${i};`);
    write(root, "src/bigFeature.ts", `${lines.join("\n")}\n`);
    const committed = baseline(root);
    fs.unlinkSync(path.join(root, "src/bigFeature.ts"));
    expect(evaluateArchitectureFitness(root, committed)).toEqual([
      "godFileLines: baseline allows 951 line(s) in src/bigFeature.ts, which now has 0 — run pnpm architecture:ratchet to lower the stale allowance",
    ]);

    const plan = planArchitectureRatchet(root, committed);
    expect(plan.changes[0]).toEqual({
      rule: "godFileLines",
      filename: "src/bigFeature.ts",
      previousAllowed: 951,
      nextAllowed: null,
      count: 0,
    });
    expect(plan.baseline.godFileLines).toEqual({});
  });

  test("rejects a god-file allowance for a path the gate stopped counting", () => {
    const root = temporaryDirectory();
    const lines = Array.from({ length: 950 }, (_, i) => `export const v${i} = ${i};`);
    write(root, "src/lib/ipc/hmux.ts", `${lines.join("\n")}\n`);
    const committed = {
      schemaVersion: 1,
      godFileLines: { "src/lib/ipc/hmux.ts": 951 },
    };
    expect(evaluateArchitectureFitness(root, committed)).toEqual([
      "godFileLines: baseline allows 951 line(s) in src/lib/ipc/hmux.ts, which now has 0 — run pnpm architecture:ratchet to lower the stale allowance",
    ]);
    expect(planArchitectureRatchet(root, committed).baseline.godFileLines).toEqual({});
  });

  test("rejects count allowances above the current count, including missing files", () => {
    const root = temporaryDirectory();
    write(
      root,
      "src/lib/feature/bridge.ts",
      'import { invoke } from "@tauri-apps/api/core";\ninvoke("kept");\n',
    );
    write(root, "src/components/panels/Detached.tsx", "export {};\n");
    const committed = {
      ...baseline(root),
      directTauriInvoke: { "src/lib/feature/bridge.ts": 3, "src/lib/feature/deleted.ts": 1 },
      componentStoreCoupling: { "src/components/panels/Detached.tsx": 1 },
      flatRootFiles: { "src/lib": 1, "src/components": 1 },
    };
    expect(evaluateArchitectureFitness(root, committed)).toEqual([
      "directTauriInvoke: baseline allows 3 site(s) in src/lib/feature/bridge.ts, which now has 1 — run pnpm architecture:ratchet to lower the stale allowance",
      "directTauriInvoke: baseline allows 1 site(s) in src/lib/feature/deleted.ts, which now has 0 — run pnpm architecture:ratchet to lower the stale allowance",
      "flatRootFiles: baseline allows 1 file(s) in src/components, which now has 0 — run pnpm architecture:ratchet to lower the stale allowance",
      "flatRootFiles: baseline allows 1 file(s) in src/lib, which now has 0 — run pnpm architecture:ratchet to lower the stale allowance",
      "componentStoreCoupling: baseline allows 1 direct @/store import in src/components/panels/Detached.tsx, which now has 0 — run pnpm architecture:ratchet to lower the stale allowance",
    ]);
  });

  test("ratchets every count section to its current count without raising any", () => {
    const root = temporaryDirectory();
    write(
      root,
      "src/lib/feature/bridge.ts",
      'import { invoke } from "@tauri-apps/api/core";\ninvoke("kept");\n',
    );
    write(
      root,
      "src/lib/feature/grown.ts",
      'import { invoke } from "@tauri-apps/api/core";\ninvoke("a");\ninvoke("b");\n',
    );
    const committed = {
      schemaVersion: 1,
      directTauriInvoke: {
        "src/lib/feature/grown.ts": 1,
        "src/lib/feature/deleted.ts": 1,
        "src/lib/feature/bridge.ts": 3,
      },
      concreteProviderBranch: { "src/lib/feature/bridge.ts": 2 },
    };

    const plan = planArchitectureRatchet(root, committed);
    expect(plan.changes).toEqual([
      {
        rule: "directTauriInvoke",
        filename: "src/lib/feature/bridge.ts",
        previousAllowed: 3,
        nextAllowed: 1,
        count: 1,
      },
      {
        rule: "directTauriInvoke",
        filename: "src/lib/feature/deleted.ts",
        previousAllowed: 1,
        nextAllowed: null,
        count: 0,
      },
      {
        rule: "concreteProviderBranch",
        filename: "src/lib/feature/bridge.ts",
        previousAllowed: 2,
        nextAllowed: null,
        count: 0,
      },
    ]);
    expect(plan.baseline).toEqual({
      schemaVersion: 1,
      directTauriInvoke: { "src/lib/feature/grown.ts": 1, "src/lib/feature/bridge.ts": 1 },
      concreteProviderBranch: {},
    });
    // Growth is never ratcheted into the baseline; the gate still rejects it.
    expect(evaluateArchitectureFitness(root, plan.baseline)).toEqual([
      "directTauriInvoke: src/lib/feature/grown.ts has 2 site(s), baseline allows 1",
    ]);
  });

  test("rejects a baseline section the gate does not measure", () => {
    const root = temporaryDirectory();
    expect(
      evaluateArchitectureFitness(root, { schemaVersion: 1, retiredRule: {} }),
    ).toEqual(["baseline: unknown section retiredRule"]);
  });

  test("allows direct Tauri core imports exactly where the fitness baseline allows invokes", () => {
    const committed = JSON.parse(
      fs.readFileSync(
        path.resolve("scripts/architecture-fitness-baseline.json"),
        "utf8",
      ),
    );
    const rule = createRequire(import.meta.url)(
      path.resolve(".dependency-cruiser.cjs"),
    ).forbidden.find(({ name }) => name === "invoke-outside-ipc");
    const debt = rule.from.pathNot.slice(1);
    expect(rule.from.pathNot[0]).toBe("^src/lib/ipc(\\.|/)");
    expect(debt).toHaveLength(Object.keys(committed.directTauriInvoke).length);
    for (const [index, filename] of Object.keys(committed.directTauriInvoke).entries()) {
      expect(new RegExp(debt[index]).test(filename), filename).toBe(true);
      expect(new RegExp(debt[index]).test(`${filename}x`), filename).toBe(false);
    }
  });

  test("orders multi-file ratchet changes by repository path", () => {
    const root = temporaryDirectory();
    const lines = Array.from({ length: 950 }, (_, i) => `export const v${i} = ${i};`);
    write(root, "src/a.ts", `${lines.slice(0, 925).join("\n")}\n`);
    write(root, "src/z.ts", `${lines.slice(0, 925).join("\n")}\n`);
    const committed = {
      ...baseline(root),
      godFileLines: {
        "src/z.ts": 951,
        "src/a.ts": 951,
      },
    };

    expect(
      planArchitectureRatchet(root, committed).changes.map(
        (change) => change.filename,
      ),
    ).toEqual(["src/a.ts", "src/z.ts"]);
  });

  test("ratchet command writes each eligible reduction exactly once", () => {
    const root = temporaryDirectory();
    const lines = Array.from({ length: 950 }, (_, i) => `export const v${i} = ${i};`);
    write(root, "src/bigFeature.ts", `${lines.join("\n")}\n`);
    const committed = baseline(root);
    write(
      root,
      "scripts/architecture-fitness-baseline.json",
      `${JSON.stringify(committed, null, 2)}\n`,
    );
    write(root, "src/bigFeature.ts", `${lines.slice(0, 925).join("\n")}\n`);

    const first = spawnSync(process.execPath, [RATCHET_SCRIPT], {
      cwd: root,
      encoding: "utf8",
    });
    expect(first.status).toBe(0);
    expect(first.stdout).toContain(
      "src/bigFeature.ts: 951 -> 926 (current 926)",
    );
    const ratcheted = fs.readFileSync(
      path.join(root, "scripts/architecture-fitness-baseline.json"),
      "utf8",
    );
    expect(JSON.parse(ratcheted).godFileLines).toEqual({
      "src/bigFeature.ts": 926,
    });

    const second = spawnSync(process.execPath, [RATCHET_SCRIPT], {
      cwd: root,
      encoding: "utf8",
    });
    expect(second.status).toBe(0);
    expect(second.stdout).toContain("has no eligible reductions");
    expect(
      fs.readFileSync(
        path.join(root, "scripts/architecture-fitness-baseline.json"),
        "utf8",
      ),
    ).toBe(ratcheted);
  });

  test("ratchet command refuses growth without rewriting the baseline", () => {
    const root = temporaryDirectory();
    const lines = Array.from({ length: 950 }, (_, i) => `export const v${i} = ${i};`);
    write(root, "src/bigFeature.ts", `${lines.join("\n")}\n`);
    const committed = `${JSON.stringify(baseline(root), null, 2)}\n`;
    write(root, "scripts/architecture-fitness-baseline.json", committed);
    write(
      root,
      "src/bigFeature.ts",
      `${lines.join("\n")}\nexport const grown = true;\n`,
    );

    const result = spawnSync(process.execPath, [RATCHET_SCRIPT], {
      cwd: root,
      encoding: "utf8",
    });
    expect(result.status).toBe(1);
    expect(result.stderr).toContain(
      "godFileLines: src/bigFeature.ts has 952 line(s), baseline allows 951",
    );
    expect(
      fs.readFileSync(
        path.join(root, "scripts/architecture-fitness-baseline.json"),
        "utf8",
      ),
    ).toBe(committed);
  });

  test("ignores test files and the ipc wrapper home (barrel + directory)", () => {
    const root = temporaryDirectory();
    const lines = Array.from({ length: 950 }, (_, i) => `export const v${i} = ${i};`);
    write(root, "src/lib/ipc.ts", `${lines.join("\n")}\n`);
    // Since the 2026-08-01 domain split the wrappers live in src/lib/ipc/; both
    // invoke calls and files over 900 lines are exempt only inside it.
    write(root, "src/lib/ipc/hmux.ts", `${lines.join("\n")}\ninvoke("x");\n`);
    write(root, "src/huge.test.ts", `${lines.join("\n")}\n`);
    write(root, "src/Huge.test.tsx", `${lines.join("\n")}\n`);
    expect(evaluateArchitectureFitness(root, baseline(root))).toEqual([]);
    expect(scanArchitecture(root).godFileLines).toEqual({});
    expect(scanArchitecture(root).directTauriInvoke).toEqual({});
  });

  test("counts non-test sources in every hand-written root, including .mjs", () => {
    const root = temporaryDirectory();
    const lines = Array.from({ length: 950 }, (_, i) => `export const v${i} = ${i};`);
    const god = `${lines.join("\n")}\n`;
    for (const filename of [
      "src/contracts/big.mjs",
      "scripts/lib/big.mjs",
      "scripts/qa/big.fixture.tsx",
      "cli/dure.mjs",
      "mobile/src/app.ts",
      // Tests, locale catalogs, other extensions and other roots stay out.
      "scripts/lib/big.test.mjs",
      "cli/lib/big.test.mjs",
      "mobile/src/app.test.ts",
      "mobile/src/locales/en.ts",
      "scripts/lib/big.d.mts",
      "scripts/big.sh",
      "mobile/qa/page.ts",
      "tools/media-capture/big.mjs",
    ]) {
      write(root, filename, god);
    }
    expect(scanArchitecture(root).godFileLines).toEqual({
      "src/contracts/big.mjs": 951,
      "mobile/src/app.ts": 951,
      "scripts/lib/big.mjs": 951,
      "scripts/qa/big.fixture.tsx": 951,
      "cli/dure.mjs": 951,
    });

    const committed = baseline(root);
    expect(evaluateArchitectureFitness(root, committed)).toEqual([]);
    write(root, "cli/dure.mjs", `${god}export const grown = true;\n`);
    write(root, "scripts/qa/newGod.mjs", god);
    expect(evaluateArchitectureFitness(root, committed)).toEqual([
      `godFileLines: scripts/qa/newGod.mjs has 951 line(s), baseline allows 0 — ${DEFAULT_ADVICE}`,
      "godFileLines: cli/dure.mjs has 952 line(s), baseline allows 951 — move the command into its own cli/lib/<name>-command.mjs module, as cli/lib/send-command.mjs is (the count is one more than wc -l; see CONTRIBUTING.md#architecture-fitness)",
    ]);
  });

  test("ratchets a god file outside src/ like any other", () => {
    const root = temporaryDirectory();
    const lines = Array.from({ length: 950 }, (_, i) => `export const v${i} = ${i};`);
    write(root, "scripts/lib/big.mjs", `${lines.join("\n")}\n`);
    write(root, "mobile/src/app.ts", `${lines.join("\n")}\n`);
    const committed = baseline(root);

    write(root, "scripts/lib/big.mjs", `${lines.slice(0, 925).join("\n")}\n`);
    write(root, "mobile/src/app.ts", `${lines.slice(0, 899).join("\n")}\n`);
    const plan = planArchitectureRatchet(root, committed);
    expect(plan.changes).toEqual([
      {
        rule: "godFileLines",
        filename: "mobile/src/app.ts",
        previousAllowed: 951,
        nextAllowed: null,
        count: 900,
      },
      {
        rule: "godFileLines",
        filename: "scripts/lib/big.mjs",
        previousAllowed: 951,
        nextAllowed: 926,
        count: 926,
      },
    ]);
    expect(plan.baseline.godFileLines).toEqual({ "scripts/lib/big.mjs": 926 });
  });

  test("exempts only generated protocol bindings from the line ratchet", () => {
    const root = temporaryDirectory();
    const lines = Array.from({ length: 950 }, (_, i) => `export const v${i} = ${i};`);
    write(root, "src/contracts/generated/terminalState/input_pb.ts", `${lines.join("\n")}\n`);
    write(root, "src/contracts/handWritten.ts", `${lines.join("\n")}\n`);
    expect(scanArchitecture(root).godFileLines).toEqual({
      "src/contracts/handWritten.ts": 951,
    });
  });

  test("still flags direct invoke outside the ipc directory", () => {
    const root = temporaryDirectory();
    write(root, "src/lib/other.ts", 'invoke("x");\n');
    expect(scanArchitecture(root).directTauriInvoke).toEqual({
      "src/lib/other.ts": 1,
    });
  });

  test("flat-root freeze: blocks new files at the root of components and lib", () => {
    const root = temporaryDirectory();
    // Test files and files in subfolders don't count; the clusters are where
    // new files belong.
    write(root, "src/lib/utils.ts", "export {};\n");
    write(root, "src/lib/utils.test.ts", "export {};\n");
    write(root, "src/lib/spaces/anything.ts", "export {};\n");
    write(root, "src/components/Toaster.tsx", "export {};\n");
    expect(scanArchitecture(root).flatRootFiles).toEqual({
      "src/components": 1,
      "src/lib": 1,
    });
    const allowed = {
      schemaVersion: 1,
      flatRootFiles: { "src/components": 1, "src/lib": 1 },
    };
    expect(evaluateArchitectureFitness(root, allowed)).toEqual([]);
    write(root, "src/lib/newFlatModule.ts", "export {};\n");
    const violations = evaluateArchitectureFitness(root, allowed);
    expect(violations).toHaveLength(1);
    expect(violations[0]).toContain("flatRootFiles: src/lib");
  });

  test("blocks a new accidental barrel while sparing designated ones and small compat re-exports", () => {
    const root = temporaryDirectory();
    const reexports = (count) =>
      Array.from({ length: count }, (_, i) => `export { a${i} } from "./m${i}";`).join("\n") + "\n";
    // free budget: two compat re-exports stay silent.
    write(root, "src/lib/compat.ts", reexports(2));
    // designated barrels are exempt at any size.
    write(root, "src/lib/ipc.ts", reexports(9));
    write(root, "src/contracts/terminalStateProtocol.ts", reexports(7));
    expect(scanArchitecture(root).barrelReexportExcess).toEqual({});

    // a third re-export makes an accidental barrel — one excess unit.
    write(root, "src/lib/hub.ts", reexports(3));
    expect(scanArchitecture(root).barrelReexportExcess).toEqual({
      "src/lib/hub.ts": 1,
    });
    const violations = evaluateArchitectureFitness(root, {
      schemaVersion: 1,
    });
    expect(
      violations.some(
        (violation) =>
          violation.includes("barrelReexportExcess: src/lib/hub.ts") &&
          violation.includes("split the module"),
      ),
    ).toBe(true);

    // multiline specifier lists and `export *` count too.
    write(
      root,
      "src/lib/hub.ts",
      'export {\n  one,\n  two,\n} from "./a";\nexport * from "./b";\nexport { three } from "./c";\n',
    );
    expect(scanArchitecture(root).barrelReexportExcess).toEqual({
      "src/lib/hub.ts": 1,
    });
  });

  test("freezes new component store coupling while keeping baseline files and tests free", () => {
    const root = temporaryDirectory();
    write(
      root,
      "src/components/spaces/Existing.tsx",
      'import { useStore } from "@/store";\nexport {};\n',
    );
    write(
      root,
      "src/components/spaces/Existing.test.tsx",
      'import { useStore } from "@/store";\nexport {};\n',
    );
    write(
      root,
      "src/components/spaces/TypesOnly.tsx",
      'import type { AppState } from "@/store";\nexport {};\n',
    );
    write(root, "src/lib/spaces/logic.ts", 'import { useStore } from "@/store";\nexport {};\n');
    // Cluster wiring hooks are the designated coupling point — exempt.
    write(
      root,
      "src/components/spaces/useSpacesWiring.ts",
      'import { useStore } from "@/store";\nexport {};\n',
    );
    expect(scanArchitecture(root).componentStoreCoupling).toEqual({
      "src/components/spaces/Existing.tsx": 1,
    });

    const allowed = {
      schemaVersion: 1,
      componentStoreCoupling: { "src/components/spaces/Existing.tsx": 1 },
    };
    expect(evaluateArchitectureFitness(root, allowed)).toEqual([]);

    write(
      root,
      "src/components/spaces/Fresh.tsx",
      'import { useStore } from "@/store";\nexport {};\n',
    );
    const violations = evaluateArchitectureFitness(root, allowed);
    expect(
      violations.some(
        (violation) =>
          violation.includes("componentStoreCoupling: src/components/spaces/Fresh.tsx") &&
          violation.includes("cluster hooks/selectors"),
      ),
    ).toBe(true);
  });

  test("freezes Korean test titles per file in src/ and mobile/src/, and only titles", () => {
    const root = temporaryDirectory();
    const ADVICE =
      "write the new test title in English; a listed test file that moves or splits takes its baseline entry along (see Architecture fitness in CONTRIBUTING.md)";
    write(
      root,
      "src/lib/feature/feature.test.ts",
      [
        'describe("한국어 묶음", () => {',
        '  it("keeps an English title", () => expect(parse("한국어 입력")).toBe("한국어"));',
        '  it.each([1, 2])("%s 번째 경우", (value) => expect(value).toBeTruthy());',
        "});",
      ].join("\n"),
    );
    write(
      root,
      "src/components/feature/Label.test.tsx",
      'it("라벨을 그린다", () => render(<Label text="한국어" />));\n',
    );
    write(root, "mobile/src/feature.test.ts", 'test("휴대폰 화면", () => {});\n');
    // Product source, scripts and English titles are other rules' business.
    write(root, "src/lib/feature/feature.ts", 'export const label = "한국어";\n');
    write(root, "scripts/feature.test.mjs", 'test("스크립트", () => {});\n');
    write(root, "src/lib/feature/english.test.ts", 'it("stays English", () => expect("한국어").toBeTruthy());\n');
    expect(scanArchitecture(root).koreanTestTitles).toEqual({
      "src/components/feature/Label.test.tsx": 1,
      "src/lib/feature/feature.test.ts": 2,
      "mobile/src/feature.test.ts": 1,
    });

    const allowed = { schemaVersion: 1, koreanTestTitles: scanArchitecture(root).koreanTestTitles };
    expect(evaluateArchitectureFitness(root, allowed)).toEqual([]);

    // A Korean title added to a listed file, and the first one in a new file.
    write(
      root,
      "src/lib/feature/feature.test.ts",
      [
        'describe("한국어 묶음", () => {',
        '  it("keeps an English title", () => expect(parse("한국어 입력")).toBe("한국어"));',
        '  it.each([1, 2])("%s 번째 경우", (value) => expect(value).toBeTruthy());',
        '  it("새 제목", () => {});',
        "});",
      ].join("\n"),
    );
    write(root, "mobile/src/fresh.test.ts", 'describe("새 파일", () => {});\n');
    expect(evaluateArchitectureFitness(root, allowed)).toEqual([
      `koreanTestTitles: src/lib/feature/feature.test.ts has 3 Korean test title(s), baseline allows 2 — ${ADVICE}`,
      `koreanTestTitles: mobile/src/fresh.test.ts has 1 Korean test title(s), baseline allows 0 — ${ADVICE}`,
    ]);

    // Translating a title leaves an allowance the ratchet lowers.
    fs.rmSync(path.join(root, "mobile/src/fresh.test.ts"));
    write(root, "mobile/src/feature.test.ts", 'test("phone screen", () => {});\n');
    write(
      root,
      "src/lib/feature/feature.test.ts",
      [
        'describe("한국어 묶음", () => {',
        '  it("keeps an English title", () => expect(parse("한국어 입력")).toBe("한국어"));',
        '  it.each([1, 2])("case %s", (value) => expect(value).toBeTruthy());',
        "});",
      ].join("\n"),
    );
    expect(evaluateArchitectureFitness(root, allowed)).toEqual([
      "koreanTestTitles: baseline allows 1 Korean test title(s) in mobile/src/feature.test.ts, which now has 0 — run pnpm architecture:ratchet to lower the stale allowance",
      "koreanTestTitles: baseline allows 2 Korean test title(s) in src/lib/feature/feature.test.ts, which now has 1 — run pnpm architecture:ratchet to lower the stale allowance",
    ]);
    const plan = planArchitectureRatchet(root, allowed);
    expect(plan.baseline.koreanTestTitles).toEqual({
      "src/components/feature/Label.test.tsx": 1,
      "src/lib/feature/feature.test.ts": 1,
    });
    expect(evaluateArchitectureFitness(root, plan.baseline)).toEqual([]);
  });

  test("bounds the control plane library and its workflow tests together", () => {
    const root = temporaryDirectory();
    const source = "crates/dure-app/control-plane/src";
    const mib = 1024 * 1024;
    for (const [file, size] of [
      ["lib.rs", 11 * mib],
      ["workflow_tests.rs", 7 * mib - 1],
      ["main.rs", 1],
      ["bin/relay.rs", 1],
      ["workflow_tests/sample.json", 1],
    ]) {
      write(root, `${source}/${file}`, "");
      fs.truncateSync(path.join(root, source, file), size);
    }
    const committed = baseline(root);
    write(root, `${source}/workflow_tests/nested/case.rs`, "a");
    expect(evaluateArchitectureFitness(root, committed)).toEqual([]);

    write(root, `${source}/workflow_tests/nested/case.rs`, "é");
    const over = `have ${18 * mib + 1} bytes of Rust source, over the ${18 * mib}-byte budget`;
    const workflow = evaluateArchitectureFitness(root, committed);
    expect(workflow).toEqual([expect.stringContaining(over)]);
    expect(workflow[0]).toContain(
      `lib (${11 * mib}), workflow_tests (${7 * mib + 1})`,
    );
    expect(workflow[0]).not.toContain("new-control-plane-test");

    fs.truncateSync(path.join(root, source, "lib.rs"), 12 * mib);
    fs.truncateSync(path.join(root, source, "workflow_tests.rs"), 6 * mib - 2);
    expect(evaluateArchitectureFitness(root, committed)).toEqual([]);
    write(root, `${source}/phone_hub/watch_tests.rs`, "b");
    const library = evaluateArchitectureFitness(root, committed);
    expect(library).toEqual([expect.stringContaining(over)]);
    expect(library[0]).toContain(
      `lib (${12 * mib}), workflow_tests (${6 * mib}), phone_hub (1)`,
    );
  });

  test("charges each library build for shared, linked and unmarked source plus its own nested modules", () => {
    const root = temporaryDirectory();
    const source = "crates/dure-app/control-plane/src";
    const files = {
      "lib.rs": "mod workflow_tests;",
      "workflow_tests.rs": [
        '#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]',
        "mod second;",
        '#[cfg_attr(all(feature = "test-workflow", not(feature = "test-service")), path = "workflow_tests/fixture.rs")]',
        '#[path = "first.rs"]',
        "mod first;",
        "mod new_tests;",
      ].join("\n"),
      "first.rs": 'include!("workflow_tests/fixture.rs");',
      "workflow_tests/fixture.rs": "fn fixture() {}",
      "workflow_tests/new_tests.rs": '#[path = "../../tests/support.rs"]\nmod linked;',
      "../tests/support.rs": "fn linked() {}",
      "workflow_tests/second.rs": "mod inside;",
      "workflow_tests/second/inside.rs": "a".repeat(80),
    };
    for (const [file, content] of Object.entries(files)) write(root, `${source}/${file}`, content);
    const limit = 18 * 1024 * 1024;
    const shared = limit - Object.values(files).join("").length + files["first.rs"].length;
    write(root, `${source}/product.rs`, "");
    fs.truncateSync(path.join(root, source, "product.rs"), shared);
    const committed = baseline(root);
    expect(evaluateArchitectureFitness(root, committed)).toEqual([]);
    fs.appendFileSync(path.join(root, source, "workflow_tests/fixture.rs"), "a");
    expect(evaluateArchitectureFitness(root, committed)).toEqual([expect.stringContaining(`test-workflow tests have ${limit + 1}`)]);
    fs.truncateSync(path.join(root, source, "first.rs"), 100);
    expect(evaluateArchitectureFitness(root, committed)).toEqual([expect.stringContaining(`test-service tests have ${limit + 10}`)]);
  });

  test("rejects versionless serializable extension DTOs", () => {
    const root = temporaryDirectory();
    write(
      root,
      "crates/dure-app/src/contract.rs",
      "#[derive(Clone, Serialize)]\npub struct ExtensionDescriptor {\n}\n",
    );
    expect(evaluateArchitectureFitness(root, baseline(root))).toContain(
      "versionedExtensionDto: crates/dure-app/src/contract.rs:2 ExtensionDescriptor must carry a V<number> suffix",
    );
  });

  test("accepts explicitly versioned serializable extension DTOs", () => {
    const root = temporaryDirectory();
    write(
      root,
      "crates/dure-app/src/contract.rs",
      "#[derive(Clone, Serialize)]\npub struct ExtensionDescriptorV1 {\n}\n",
    );
    expect(evaluateArchitectureFitness(root, baseline(root))).toEqual([]);
  });

  test("rejects versionless serializable DTOs in the protocol leaf", () => {
    const root = temporaryDirectory();
    write(
      root,
      "crates/dure-app/protocol/src/git_checkout.rs",
      "#[derive(Clone, Serialize)]\npub struct GitCheckoutRequest {\n}\n",
    );
    expect(evaluateArchitectureFitness(root, baseline(root))).toContain(
      "versionedExtensionDto: crates/dure-app/protocol/src/git_checkout.rs:2 GitCheckoutRequest must carry a V<number> suffix",
    );
  });
});
