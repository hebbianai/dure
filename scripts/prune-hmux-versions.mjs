#!/usr/bin/env node

// `pnpm hmux:prune`: preview, or with --apply remove, the Hmux builds nothing
// uses any more. The store's own current CLI does it (`hmux builds prune`),
// the same one `scripts/install-hmux.sh` asks after an install, so what counts
// as in use has one owner.
// Arguments go to that command unchanged; `hmux builds prune --help` lists
// them.

import { spawnSync } from "node:child_process";
import path from "node:path";
import process from "node:process";

const PRUNE_CAPABILITY = "installed_build_prune_v1";

function namedInstallRoot(argv) {
  for (let index = 0; index < argv.length; index += 1) {
    if (argv[index] === "--install-root") return argv[index + 1];
    if (argv[index].startsWith("--install-root=")) {
      return argv[index].slice("--install-root=".length);
    }
  }
  return undefined;
}

const argv = process.argv.slice(2);
const named = namedInstallRoot(argv);
const installRoot =
  named ||
  process.env.HMUX_INSTALL_ROOT ||
  (process.env.HOME && path.join(process.env.HOME, ".local/share/hmux"));
if (!installRoot) {
  console.error("hmux:prune: HMUX_INSTALL_ROOT or HOME is required");
  process.exit(1);
}
if (process.platform === "win32") {
  console.error("hmux:prune: Hmux prunes installed builds on macOS and Linux only");
  process.exit(1);
}
const cli = path.join(installRoot, "current/bin/hmux");
const capabilities = spawnSync(cli, ["capabilities"], { encoding: "utf8" });
if (capabilities.error?.code === "ENOENT") {
  console.error(`hmux:prune: ${installRoot} has no current Hmux CLI at ${cli}`);
  process.exit(1);
}
if (capabilities.error || capabilities.status !== 0) {
  const detail = capabilities.error?.message ?? capabilities.stderr.trim();
  console.error(`hmux:prune: ${cli} capabilities failed: ${detail}`);
  process.exit(1);
}
if (!capabilities.stdout.split("\n").includes(PRUNE_CAPABILITY)) {
  console.error(
    `hmux:prune: ${cli} cannot prune builds; install a newer Hmux with pnpm hmux:install`,
  );
  process.exit(1);
}
const prune = spawnSync(
  cli,
  [
    "builds",
    "prune",
    ...(named ? [] : ["--install-root", installRoot]),
    ...argv,
  ],
  { stdio: "inherit" },
);
process.exit(prune.status ?? 1);
