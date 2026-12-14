import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

/**
 * The repository-pinned Rust of the person who runs the script tests, as the
 * variables a fixture keeps after it gives a child another HOME or working
 * directory: RUSTUP_HOME and CARGO_HOME at that person's homes, and
 * RUSTUP_TOOLCHAIN at the toolchain rust-toolchain.toml pins in `root`.
 * Without them a fixture's cargo or rustc looks for a toolchain in the
 * fixture's empty home and installs one, or times out. CI's test user exports
 * the same three (ci-script-test-user.sh). Only unset variables are returned,
 * and none when rustup is missing: then there is nothing to pin.
 */
export function pinnedRustEnvironment(
  root,
  environment = process.env,
  run = spawnSync,
) {
  const rustup = (args) => {
    const result = run("rustup", args, {
      cwd: root,
      encoding: "utf8",
      env: environment,
    });
    return result.status === 0 ? result.stdout.trim() : "";
  };
  const pinned = {};
  if (!environment.RUSTUP_HOME) {
    const home = rustup(["show", "home"]);
    if (home) pinned.RUSTUP_HOME = home;
  }
  if (!environment.CARGO_HOME) {
    const home = path.join(environment.HOME || os.homedir(), ".cargo");
    if (fs.existsSync(home)) pinned.CARGO_HOME = home;
  }
  if (!environment.RUSTUP_TOOLCHAIN) {
    // "1.97.1-aarch64-apple-darwin (overridden by '…/rust-toolchain.toml')"
    const toolchain = rustup(["show", "active-toolchain"]).split(/\s/)[0];
    if (toolchain) pinned.RUSTUP_TOOLCHAIN = toolchain;
  }
  return pinned;
}
