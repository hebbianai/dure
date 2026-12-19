#!/usr/bin/env node

// Builds the backend's two native programs for this Linux computer's
// architecture, so that they start with the oldest glibc a server may have:
//
//   build-linux-backend.mjs <new-output-directory>
//
// A program asks for the newest version of each C function that the computer
// it is linked on has, so one built on Ubuntu 22.04 asks for glibc 2.34. Zig
// brings the function lists of every glibc. As C compiler and linker it ties
// the programs to the one MINIMUM_GLIBC names, on any runner. The desktop app
// isn't built this way: it needs the runner's WebKitGTK anyway.
//
// stage-dure-cli.mjs calls it for every Linux package, a contributor's too.

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { MINIMUM_GLIBC } from "../cli/lib/backend-install-host.mjs";
import { requireGlibcAtMost } from "./lib/linux-glibc.mjs";
import { nativeBuildCommand } from "./lib/native-build-slot.mjs";

const repositoryRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const PROGRAMS = ["dure-control-plane", "dure-claude-process-relay"];

/** The Zig release that also builds the terminal core
 * (ensure-ghostty-vt-proof.mjs), for the two runners' architectures. */
const ZIG_VERSION = "0.16.0";
const ZIG = Object.freeze({
  x64: { name: "x86_64", sha256: "70e49664a74374b48b51e6f3fdfbf437f6395d42509050588bd49abe52ba3d00" },
  arm64: { name: "aarch64", sha256: "ea4b09bfb22ec6f6c6ceac57ab63efb6b46e17ab08d21f69f3a48b38e1534f17" },
});

/** What cargo needs to compile and link for `arch` with `zig`. */
export function zigBuild({ arch, zig, root = repositoryRoot }) {
  const { name } = ZIG[arch];
  const target = `${name}-unknown-linux-gnu`;
  const variable = target.replaceAll("-", "_");
  const compiler = path.join(root, "scripts/zig-linux-gnu-cc.sh");
  return {
    target,
    environment: {
      DURE_ZIG: zig,
      DURE_ZIG_TARGET: `${name}-linux-gnu.${MINIMUM_GLIBC.join(".")}`,
      [`CC_${variable}`]: compiler,
      [`AR_${variable}`]: path.join(root, "scripts/zig-linux-gnu-ar.sh"),
      [`CARGO_TARGET_${variable.toUpperCase()}_LINKER`]: compiler,
    },
  };
}

const digest = (file) => createHash("sha256").update(fs.readFileSync(file)).digest("hex");

/** The pinned Zig's archive, kept between builds by its digest, which alone
 * decides whether a download or a kept file is used. */
function zigArchive({ arch, work, environment }) {
  const { name, sha256 } = ZIG[arch];
  const cache = path.join(environment.XDG_CACHE_HOME || path.join(os.homedir(), ".cache"), "dure-build");
  const kept = path.join(cache, `zig-${ZIG_VERSION}-${name}-linux.tar.xz`);
  if (fs.existsSync(kept) && digest(kept) === sha256) return kept;
  const archive = path.join(work, "zig.tar.xz");
  execFileSync("curl", [
    "--disable", "--fail", "--silent", "--show-error", "--location", "--proto", "=https", "--proto-redir", "=https",
    "--connect-timeout", "20", "--max-time", "240", "--retry", "3", "--retry-delay", "10", "--retry-all-errors",
    "--output", archive, `https://ziglang.org/download/${ZIG_VERSION}/zig-${name}-linux-${ZIG_VERSION}.tar.xz`,
  ], { stdio: "inherit" });
  const actual = digest(archive);
  if (actual !== sha256) throw new Error(`the downloaded Zig ${ZIG_VERSION} has SHA-256 ${actual}, not the pinned ${sha256}`);
  fs.mkdirSync(cache, { recursive: true });
  // Another build may keep the same file at the same time: the rename is whole.
  const staged = `${kept}.${process.pid}`;
  fs.copyFileSync(archive, staged);
  fs.renameSync(staged, kept);
  return archive;
}

/** Unpacks the pinned Zig into `work` and returns its executable. */
function unpackZig({ arch, work, environment }) {
  execFileSync("tar", ["-xJf", zigArchive({ arch, work, environment }), "-C", work], { stdio: "inherit" });
  return path.join(work, `zig-${ZIG[arch].name}-linux-${ZIG_VERSION}`, "zig");
}

export async function buildLinuxBackend({
  output,
  root = repositoryRoot,
  platform = process.platform,
  arch = process.arch,
  environment = process.env,
}) {
  if (platform !== "linux" || !ZIG[arch]) {
    throw new Error(`the Linux backend is built on Linux for x86_64 or ARM64, not on ${platform} ${arch}`);
  }
  fs.mkdirSync(output);
  const work = fs.mkdtempSync(path.join(os.tmpdir(), "dure-linux-backend-"));
  try {
    const build = zigBuild({ arch, zig: unpackZig({ arch, work, environment }), root });
    const workspace = path.join(root, "crates/dure-app");
    const targetDirectory = path.resolve(environment.CARGO_TARGET_DIR ?? path.join(workspace, "target"));
    const cargo = nativeBuildCommand("cargo", [
      "build", "--release", "--locked", "--target", build.target, "--target-dir", targetDirectory,
      "--manifest-path", path.join(workspace, "Cargo.toml"), "--package", "dure-control-plane",
    ], { environment });
    execFileSync(cargo.command, cargo.args, {
      cwd: root,
      env: {
        ...environment,
        ...build.environment,
        ZIG_GLOBAL_CACHE_DIR: path.join(work, "cache"),
        ZIG_LOCAL_CACHE_DIR: path.join(work, "local-cache"),
      },
      stdio: "inherit",
    });
    for (const program of PROGRAMS) {
      const built = path.join(targetDirectory, build.target, "release", program);
      requireGlibcAtMost(built, MINIMUM_GLIBC);
      fs.copyFileSync(built, path.join(output, program), fs.constants.COPYFILE_EXCL);
      fs.chmodSync(path.join(output, program), 0o755);
    }
  } finally {
    fs.rmSync(work, { recursive: true, force: true });
  }
  return output;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  try {
    if (process.argv.length !== 3) throw new Error("usage: build-linux-backend.mjs <new-output-directory>");
    const output = await buildLinuxBackend({ output: path.resolve(process.argv[2]) });
    console.log(`Built ${PROGRAMS.join(" and ")} for glibc ${MINIMUM_GLIBC.join(".")} in ${output}`);
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
