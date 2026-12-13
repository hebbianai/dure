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
  it("names every CLI module but the owner that loads child_process", () => {
    write("cli/lib/program-launch.mjs", 'import * as childProcess from "node:child_process";\n');
    write("cli/lib/static.mjs", 'import { spawnSync } from "node:child_process";\n');
    write("cli/lib/dynamic.mjs", 'const { spawn } = await import("child_process");\n');
    write("cli/dure.mjs", 'export { execFile } from "node:child_process";\n');
    write("cli/lib/nested/old.js", 'import { fork } from "child_process";\n');
    write(
      "cli/lib/mentions.mjs",
      '// node:child_process is not loaded here\nconst name = "child_process";\n' +
        'import { spawnSync } from "./program-launch.mjs";\n',
    );
    write("cli/node_modules/dependency/index.mjs", 'import "node:child_process";\n');
    write("scripts/tool.mjs", 'import { spawnSync } from "node:child_process";\n');
    expect(programLaunchBoundaryViolations(root)).toEqual([
      "cli/dure.mjs loads child_process; start programs through cli/lib/program-launch.mjs",
      "cli/lib/dynamic.mjs loads child_process; start programs through cli/lib/program-launch.mjs",
      "cli/lib/nested/old.js loads child_process; start programs through cli/lib/program-launch.mjs",
      "cli/lib/static.mjs loads child_process; start programs through cli/lib/program-launch.mjs",
    ]);
  });

  it("holds for the CLI in this checkout", () => {
    expect(programLaunchBoundaryViolations(resolve(import.meta.dirname, ".."))).toEqual([]);
  });
});
