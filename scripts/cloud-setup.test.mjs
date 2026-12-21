import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, it } from "vitest";

// Expose only the shell utilities and fixtures. Never run the host's installer.
it.skipIf(process.platform === "win32").each([
  ["root", 0, "absent", true],
  ["a user with passwordless sudo", 1000, "allowed", true],
  ["a user without sudo", 1000, "absent", false],
  ["a user whose sudo needs a password", 1000, "denied", false],
])("sets up Node and Rust for %s", (_, uid, sudo, installsPackages) => {
  const home = mkdtempSync(join(tmpdir(), "dure-cloud-setup-"));
  try {
    for (const name of ["dirname", "tr", "env", "awk", "grep"]) {
      symlinkSync(`/usr/bin/${name}`, join(home, name));
    }
    symlinkSync("/bin/mkdir", join(home, "mkdir"));
    const stub = (name, body) => writeFileSync(join(home, name), `#!/bin/sh\n${body}\n`, { mode: 0o700 });
    stub("uname", "echo Linux");
    stub("id", `echo ${uid}`);
    if (sudo === "allowed") stub("sudo", '[ "$1" = -n ] || exit 2; shift; echo sudo; "$@"');
    if (sudo === "denied") stub("sudo", "exit 1");
    stub("node", '[ "$1" != --version ] || echo "v$(tr -d \'[:space:]\' < .node-version)"');
    stub("rustc", "echo 'host: x86_64-unknown-linux-gnu'");
    for (const name of ["apt-get", "corepack", "git", "rustup", "cargo"]) stub(name, `echo "${name} $*"`);

    const result = spawnSync("/bin/bash", ["scripts/cloud-setup.sh"], {
      env: { HOME: home, PATH: home },
      encoding: "utf8",
    });
    expect(result.status, result.stderr).toBe(0);
    expect(result.stdout.includes("sudo")).toBe(sudo === "allowed");
    expect(result.stdout.includes("apt-get update")).toBe(installsPackages);
    expect(result.stdout.includes("apt-get install")).toBe(installsPackages);
    if (!installsPackages) expect(result.stderr.trim()).toMatch(/^Skipping .*build-essential .*librsvg2-dev$/);
    if (uid !== 0) expect(result.stdout).toContain(`corepack enable --install-directory ${home}/.local/bin pnpm`);
    expect(result.stdout).toContain("corepack pnpm install --frozen-lockfile");
    expect(result.stdout).toContain("rustup toolchain install");
    expect(result.stdout).toContain("cargo fetch --locked");
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
});
