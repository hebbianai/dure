import { existsSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { installedProgram, spawnSync } from "./program-launch.mjs";

const root = (home) => join(home, ".local", "share", "hebbian-ide-cli");
// Stable's bin survives updates and goes away even if a dev channel stays.
const receipt = (home) => join(root(home), "bin", ".windows-cli-path");

function update(action, home, node, run) {
  const program = installedProgram("dure-control-plane", "win32", node);
  const result = run(program, ["windows-cli-path", action, home], {
    encoding: "utf8", windowsHide: true, timeout: 5_000,
  });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(result.stderr?.trim() || "Could not update the user PATH");
}

/** Only the packaged app runs this bootstrap, after promoting its stable CLI. */
export function installWindowsCliPath({
  home, channel, platform = process.platform, environment = process.env, node = process.execPath, run = spawnSync,
}) {
  if (platform !== "win32" || channel !== "stable" || environment.NODE_ENV === "test" || environment.VITEST ||
      !/[\\/]resources[\\/]dure-cli[\\/]versions[\\/][^\\/]+[\\/]bin[\\/]node\.exe$/iu.test(node) ||
      existsSync(receipt(home))) return;
  try {
    update("install", home, node, run);
  } catch {
    // The CLI still works in Dure. A missing receipt lets doctor explain
    // the manual fix and the next startup retry a transient failure.
  }
}

export function removeWindowsCliPath(home) {
  if (process.platform === "win32" && existsSync(receipt(home))) {
    update("remove", home, process.execPath, spawnSync);
  }
}

export function windowsCliPathProblem({ home = homedir(), channel, platform = process.platform }) {
  if (platform !== "win32" || channel !== "stable" || existsSync(receipt(home))) return [];
  const folder = join(root(home), "current", "commands");
  if (!existsSync(join(folder, "dure.exe"))) return [];
  return [{
    id: "windows-cli-path", label: "dure in new terminals", ok: false, state: "unavailable",
    guidance: `Dure could not update your user PATH, so add ${folder} to it.`,
  }];
}
