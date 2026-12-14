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

const DRIVER = "crates/dure-app/control-plane/provider-drivers/claude";

describe("program launch boundary", () => {
  it("names every shipped module but its package's owner that reaches child_process", () => {
    write("cli/lib/program-launch.mjs", 'import * as childProcess from "node:child_process";\n');
    write(`${DRIVER}/program-launch.mjs`, 'import * as childProcess from "node:child_process";\n');
    write("cli/lib/static.mjs", 'import { spawnSync } from "node:child_process";\n');
    write("cli/lib/side-effect.mjs", 'import "child_process";\n');
    write("cli/lib/dynamic.mjs", 'const { spawn } = await import("child_process");\n');
    write("cli/lib/template.mjs", "const { spawn } = await import(`node:child_process`);\n");
    write("cli/dure.mjs", 'export { execFile } from "node:child_process";\n');
    write("cli/lib/nested/old.cjs", 'const { fork } = require("child_process");\n');
    write(`${DRIVER}/provision.mjs`, 'import { spawn } from "node:child_process";\n');
    write(`${DRIVER}/provision.test.mjs`, 'import { spawn } from "node:child_process";\n');
    write(`${DRIVER}/node_modules/sdk/index.mjs`, 'import "node:child_process";\n');
    write("cli/node_modules/dependency/index.mjs", 'import "node:child_process";\n');
    write("scripts/tool.mjs", 'import { spawnSync } from "node:child_process";\n');
    write(
      "cli/lib/mentions.mjs",
      '// node:child_process and createRequire are not used here\n' +
        'const name = "child_process";\nconst words = "process.binding getBuiltinModule";\n' +
        'import { spawnSync } from "./program-launch.mjs";\nconst cwd = options.binding.cwd;\n',
    );
    const cli = "start programs through cli/lib/program-launch.mjs";
    const driver = `start programs through ${DRIVER}/program-launch.mjs`;
    expect(programLaunchBoundaryViolations(root)).toEqual([
      `cli/dure.mjs uses child_process; ${cli}`,
      `cli/lib/dynamic.mjs uses child_process; ${cli}`,
      `cli/lib/nested/old.cjs uses child_process; ${cli}`,
      `cli/lib/side-effect.mjs uses child_process; ${cli}`,
      `cli/lib/static.mjs uses child_process; ${cli}`,
      `cli/lib/template.mjs uses child_process; ${cli}`,
      `${DRIVER}/provision.mjs uses child_process; ${driver}`,
    ]);
  });

  it("names a module that reaches Node's built-ins around an import", () => {
    write("cli/lib/program-launch.mjs", "");
    write(`${DRIVER}/program-launch.mjs`, "");
    const reaches = {
      "loads.mjs": ['import { createRequire } from "node:module";\nconst load = createRequire(import.meta.url);\nload("child_process");\n', "createRequire"],
      "passes.mjs": ['import { createRequire } from "node:module";\nconst load = createRequire(import.meta.url);\nrun(load);\n', "createRequire"],
      "inline.mjs": ['import { createRequire } from "node:module";\ncreateRequire(import.meta.url)("child_process");\n', "createRequire"],
      "renamed.mjs": ['import { createRequire as make } from "node:module";\nmake(import.meta.url)("x");\n', "node:module"],
      "namespace.mjs": ['import * as m from "node:module";\nm.createRequire(import.meta.url);\n', "node:module"],
      "default.mjs": ['import Module from "node:module";\n', "node:module"],
      "hooks.mjs": ['import { registerHooks } from "node:module";\n', "node:module"],
      "reexport.mjs": ['export * from "module";\n', "node:module"],
      "imported.mjs": ['const m = await import("node:module");\n', "node:module"],
      "builtin.mjs": ['process.getBuiltinModule("node:child_process");\n', "process.getBuiltinModule"],
      "builtin-elsewhere.mjs": ['const load = host.getBuiltinModule;\n', "getBuiltinModule"],
      "binding.mjs": ['process.binding("spawn_sync");\n', "process.binding"],
      "linked.mjs": ['process._linkedBinding("x");\n', "process._linkedBinding"],
      "dlopen.mjs": ['process.dlopen(module, "x.node");\n', "process.dlopen"],
      "indexed.mjs": ['process["binding"]("spawn_sync");\n', "process.binding"],
      "computed.mjs": ['const name = "bind" + "ing";\nprocess[name]("spawn_sync");\n', "process[…]"],
      "global.mjs": ['globalThis.process.binding("spawn_sync");\n', "process.binding"],
      "destructured.mjs": ['const { binding: open } = process;\n', "process.binding"],
      "named.mjs": ['import { binding } from "node:process";\n', "process.binding"],
      "aliased.mjs": ['import proc from "node:process";\nproc.binding("spawn_sync");\n', "process.binding"],
      "imported-process.mjs": ['const p = await import("process");\n', "node:process"],
    };
    for (const [name, [source]] of Object.entries(reaches)) write(`cli/lib/${name}`, source);
    write(
      `${DRIVER}/resolves.mjs`,
      'import { createRequire } from "node:module";\nconst require = createRequire(import.meta.url);\n' +
        'const entry = require.resolve("sdk");\nimport process from "node:process";\nconst env = process.env;\n',
    );
    const owner = "start programs through cli/lib/program-launch.mjs";
    expect(programLaunchBoundaryViolations(root)).toEqual(
      Object.entries(reaches)
        .map(([name, [, reach]]) => `cli/lib/${name} uses ${reach}; ${owner}`)
        .sort(),
    );
  });

  it("holds for the CLI and the driver in this checkout", () => {
    expect(programLaunchBoundaryViolations(resolve(import.meta.dirname, ".."))).toEqual([]);
  });
});
