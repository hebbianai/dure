import { spawnSync } from "node:child_process";
import { homedir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const repositoryRoot = fileURLToPath(new URL("../..", import.meta.url));

/**
 * The repository-pinned Rust of the person running the tests, as the variables
 * a fixture keeps when it gives a child a disposable home: RUSTUP_HOME and
 * CARGO_HOME at that person's homes, and RUSTUP_TOOLCHAIN at the toolchain
 * rust-toolchain.toml pins. Without them the child's cargo or rustc looks for
 * a toolchain in the empty home, where rustup installs one or times out.
 *
 * A variable the environment already sets is kept: CI's test user exports all
 * three (ci-script-test-user.sh). CARGO_HOME otherwise is cargo's own default,
 * `<HOME>/.cargo`; the rustup values are left out when rustup can't answer,
 * as on a host without Rust. Resolve it before fixtures substitute their homes.
 */
export function rustToolchainTestEnvironment({
  environment = process.env,
  run = spawnSync,
} = {}) {
  const rustup = (...args) => {
    const result = run("rustup", args, {
      cwd: repositoryRoot,
      encoding: "utf8",
      env: environment,
      // rustup reports here when it first installs the pinned toolchain.
      stdio: ["ignore", "pipe", "inherit"],
    });
    return result.status === 0 ? result.stdout.trim() : "";
  };
  const resolved = {
    RUSTUP_HOME: environment.RUSTUP_HOME || rustup("show", "home"),
    CARGO_HOME:
      environment.CARGO_HOME || join(environment.HOME || homedir(), ".cargo"),
    // "1.97.1-aarch64-apple-darwin (overridden by '…/rust-toolchain.toml')"
    RUSTUP_TOOLCHAIN:
      environment.RUSTUP_TOOLCHAIN ||
      rustup("show", "active-toolchain").split(/\s+/u)[0],
  };
  return Object.fromEntries(
    Object.entries(resolved).filter(([, value]) => value),
  );
}
