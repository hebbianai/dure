import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { programLaunchBoundaryViolations } from "./lib/program-launch-boundary.mjs";

let root;

function write(relativePath, contents) {
  const pathname = join(root, relativePath);
  mkdirSync(dirname(pathname), { recursive: true });
  writeFileSync(pathname, contents);
}

beforeEach(() => {
  root = mkdtempSync(join(tmpdir(), "program-launch-boundary-"));
});

afterEach(() => {
  rmSync(root, { recursive: true, force: true });
});

describe("program launch boundary", () => {
  it("names every CLI module but the owner that reaches child_process", () => {
    write("cli/lib/program-launch.mjs", 'import * as childProcess from "node:child_process";\n');
    write("cli/lib/static.mjs", 'import { spawnSync } from "node:child_process";\n');
    write("cli/lib/side-effect.mjs", 'import "child_process";\n');
    write("cli/lib/dynamic.mjs", 'const { spawn } = await import("child_process");\n');
    write("cli/lib/template.mjs", "const { spawn } = await import(`node:child_process`);\n");
    write("cli/dure.mjs", 'export { execFile } from "node:child_process";\n');
    write("cli/lib/nested/old.cjs", 'const { fork } = require("child_process");\n');
    write(
      "cli/lib/required.mjs",
      'import { createRequire } from "node:module";\nconst load = createRequire(import.meta.url);\n',
    );
    write("cli/lib/namespace.mjs", 'import * as m from "node:module";\nm.createRequire(import.meta.url);\n');
    write("cli/lib/builtin.mjs", 'process.getBuiltinModule("node:child_process");\n');
    write("cli/lib/binding.mjs", 'process.binding("spawn_sync");\n');
    write("cli/lib/linked.mjs", 'process._linkedBinding("x");\n');
    write(
      "cli/lib/mentions.mjs",
      '// node:child_process and createRequire are not used here\n' +
        'const name = "child_process";\nconst words = "process.binding getBuiltinModule";\n' +
        'import { spawnSync } from "./program-launch.mjs";\n',
    );
    write("cli/node_modules/dependency/index.mjs", 'import "node:child_process";\n');
    write("scripts/tool.mjs", 'import { spawnSync } from "node:child_process";\n');
    const owner = "start programs through cli/lib/program-launch.mjs";
    expect(programLaunchBoundaryViolations(root)).toEqual([
      `cli/dure.mjs uses child_process; ${owner}`,
      `cli/lib/binding.mjs uses process.binding; ${owner}`,
      `cli/lib/builtin.mjs uses getBuiltinModule; ${owner}`,
      `cli/lib/dynamic.mjs uses child_process; ${owner}`,
      `cli/lib/linked.mjs uses _linkedBinding; ${owner}`,
      `cli/lib/namespace.mjs uses createRequire; ${owner}`,
      `cli/lib/nested/old.cjs uses child_process; ${owner}`,
      `cli/lib/required.mjs uses createRequire; ${owner}`,
      `cli/lib/side-effect.mjs uses child_process; ${owner}`,
      `cli/lib/static.mjs uses child_process; ${owner}`,
      `cli/lib/template.mjs uses child_process; ${owner}`,
    ]);
  });

  it("holds for the CLI in this checkout", () => {
    expect(programLaunchBoundaryViolations(resolve(import.meta.dirname, ".."))).toEqual([]);
  });
});
