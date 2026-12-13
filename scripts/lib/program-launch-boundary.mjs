import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { moduleSpecifiers } from "./module-import-closure.mjs";

// The CLI payload starts every program through one module, which runs a bare
// program name on Windows by its full path from PATH.
const OWNER = "cli/lib/program-launch.mjs";
const PROCESS_MODULES = new Set(["child_process", "node:child_process"]);
const MODULE = /\.[cm]?js$/u;

function modulesBelow(root, folder) {
  const pending = [folder];
  const modules = [];
  while (pending.length > 0) {
    const current = pending.pop();
    for (const entry of readdirSync(path.join(root, current), { withFileTypes: true })) {
      const relativePath = path.posix.join(current, entry.name);
      if (entry.isDirectory() && entry.name !== "node_modules") pending.push(relativePath);
      else if (entry.isFile() && MODULE.test(entry.name)) modules.push(relativePath);
    }
  }
  return modules.sort();
}

/** CLI modules other than the owner that load child_process. */
export function programLaunchBoundaryViolations(root) {
  return modulesBelow(root, "cli")
    .filter((relativePath) => relativePath !== OWNER)
    .filter((relativePath) =>
      moduleSpecifiers(relativePath, readFileSync(path.join(root, relativePath), "utf8")).some(
        (specifier) => PROCESS_MODULES.has(specifier),
      ),
    )
    .map((relativePath) => `${relativePath} loads child_process; start programs through ${OWNER}`);
}
