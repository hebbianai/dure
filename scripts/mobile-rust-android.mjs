#!/usr/bin/env node
// Compiles the phone's native crate (`mobile/src-tauri`) for Android
// (`aarch64-linux-android`) using an Android NDK toolchain (#2156).
//
// Resolution order for the NDK:
// 1. Explicit environment variables (`ANDROID_NDK_LATEST_HOME`,
//    `ANDROID_NDK_HOME`, `ANDROID_NDK_ROOT`, `NDK_HOME`).
// 2. Installed SDK `ndk/<version>` directories (newest valid version first),
//    including GitHub-hosted Ubuntu's `/usr/local/lib/android/sdk/ndk`.
// 3. Dure's local cache (`~/.cache/Dure/android-ndk/<release>`).
// 4. On Linux x86_64 only, downloads and SHA-256-verifies the pinned NDK into
//    Dure's cache (so persistent self-hosted runners and contributor Linux
//    machines without Android Studio work without system package installs).

import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const ANDROID_TARGET = "aarch64-linux-android";
// Matches `minSdk = 24` in `mobile/src-tauri/gen/android/app/build.gradle.kts`.
export const ANDROID_API_LEVEL = 24;
export const PINNED_LINUX_NDK = Object.freeze({
  release: "r27d",
  version: "27.3.13750724",
  archiveName: "android-ndk-r27d-linux.zip",
  directoryName: "android-ndk-r27d",
  url: "https://dl.google.com/android/repository/android-ndk-r27d-linux.zip",
  sha256: "601246087a682d1944e1e16dd85bc6e49560fe8b6d61255be2829178c8ed15d9",
});

const REPOSITORY_ROOT = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "..",
);

const NDK_ENV_VARS = Object.freeze([
  "ANDROID_NDK_LATEST_HOME",
  "ANDROID_NDK_HOME",
  "ANDROID_NDK_ROOT",
  "NDK_HOME",
]);

export function ndkHostTag(platform = process.platform, arch = process.arch) {
  if (platform === "linux" && arch === "x64") return "linux-x86_64";
  // Google ships universal macOS toolchain binaries under `darwin-x86_64`.
  if (platform === "darwin" && (arch === "arm64" || arch === "x64")) {
    return "darwin-x86_64";
  }
  if (platform === "win32" && arch === "x64") return "windows-x86_64";
  return null;
}

export function ndkToolchainBinaries(
  ndkRoot,
  platform = process.platform,
  arch = process.arch,
) {
  const hostTag = ndkHostTag(platform, arch);
  if (!hostTag || !ndkRoot) return null;
  const binDir = path.join(
    ndkRoot,
    "toolchains",
    "llvm",
    "prebuilt",
    hostTag,
    "bin",
  );
  const ccName =
    platform === "win32"
      ? `${ANDROID_TARGET}${ANDROID_API_LEVEL}-clang.cmd`
      : `${ANDROID_TARGET}${ANDROID_API_LEVEL}-clang`;
  const arName = platform === "win32" ? "llvm-ar.exe" : "llvm-ar";
  const cc = path.join(binDir, ccName);
  const ar = path.join(binDir, arName);
  if (!fs.existsSync(cc) || !fs.existsSync(ar)) return null;
  return { ndkRoot, binDir, cc, ar };
}

export function compareNdkVersionNamesDesc(left, right) {
  const leftParts = left.split(/[^0-9]+/).filter(Boolean).map(Number);
  const rightParts = right.split(/[^0-9]+/).filter(Boolean).map(Number);
  const length = Math.max(leftParts.length, rightParts.length);
  for (let index = 0; index < length; index += 1) {
    const delta = (rightParts[index] ?? 0) - (leftParts[index] ?? 0);
    if (delta !== 0) return delta;
  }
  return right.localeCompare(left);
}

export function defaultNdkCacheRoot(env = process.env, home = os.homedir()) {
  if (env.DURE_ANDROID_NDK_CACHE_ROOT) {
    return path.resolve(env.DURE_ANDROID_NDK_CACHE_ROOT);
  }
  const cacheBase = env.XDG_CACHE_HOME
    ? path.resolve(env.XDG_CACHE_HOME)
    : path.join(home, ".cache");
  return path.join(cacheBase, "Dure", "android-ndk");
}

function sdkNdkRoots(env, platform, home, systemRoots) {
  const roots = [];
  for (const key of ["ANDROID_HOME", "ANDROID_SDK_ROOT"]) {
    if (env[key]) roots.push(path.join(env[key], "ndk"));
  }
  if (platform === "linux") {
    roots.push(path.join(home, "Android", "Sdk", "ndk"));
    roots.push(...(systemRoots ?? ["/usr/local/lib/android/sdk/ndk"]));
  } else if (platform === "darwin") {
    roots.push(path.join(home, "Library", "Android", "sdk", "ndk"));
  } else if (platform === "win32" && env.LOCALAPPDATA) {
    roots.push(path.join(env.LOCALAPPDATA, "Android", "Sdk", "ndk"));
  }
  return [...new Set(roots)];
}

export function findInstalledAndroidNdk({
  env = process.env,
  platform = process.platform,
  arch = process.arch,
  home = os.homedir(),
  systemSdkNdkRoots,
} = {}) {
  for (const key of NDK_ENV_VARS) {
    const value = env[key]?.trim();
    if (!value) continue;
    const found = ndkToolchainBinaries(value, platform, arch);
    if (found) return { ...found, source: key };
  }

  for (const root of sdkNdkRoots(env, platform, home, systemSdkNdkRoots)) {
    if (!fs.existsSync(root)) continue;
    let entries;
    try {
      entries = fs
        .readdirSync(root, { withFileTypes: true })
        .filter((entry) => entry.isDirectory() || entry.isSymbolicLink())
        .map((entry) => entry.name)
        .sort(compareNdkVersionNamesDesc);
    } catch {
      continue;
    }
    for (const version of entries) {
      const found = ndkToolchainBinaries(
        path.join(root, version),
        platform,
        arch,
      );
      if (found) return { ...found, source: root };
    }
  }

  const cached = path.join(
    defaultNdkCacheRoot(env, home),
    PINNED_LINUX_NDK.release,
  );
  const foundCached = ndkToolchainBinaries(cached, platform, arch);
  if (foundCached) return { ...foundCached, source: "cache" };

  return null;
}

async function sha256File(filePath) {
  return await new Promise((resolve, reject) => {
    const hash = createHash("sha256");
    const stream = fs.createReadStream(filePath);
    stream.on("data", (chunk) => hash.update(chunk));
    stream.on("error", reject);
    stream.on("end", () => resolve(hash.digest("hex")));
  });
}

function extractZip(archivePath, destinationDir) {
  const unzip = spawnSync("unzip", ["-q", archivePath, "-d", destinationDir], {
    stdio: "inherit",
  });
  if (unzip.error?.code !== "ENOENT") {
    if (unzip.error) throw unzip.error;
    if (unzip.status !== 0) {
      throw new Error(`unzip exited with status ${unzip.status}`);
    }
    return;
  }

  // Fallback for minimal Linux hosts without `unzip`: preserve POSIX mode bits
  // and symlinks so clang wrappers and shared libraries remain executable.
  const pythonScript = `
import os, stat, sys, zipfile
archive_path, dest = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(archive_path) as zf:
    for info in zf.infolist():
        target = os.path.join(dest, info.filename)
        mode = info.external_attr >> 16
        if stat.S_ISLNK(mode):
            os.makedirs(os.path.dirname(target), exist_ok=True)
            if os.path.lexists(target):
                os.unlink(target)
            os.symlink(zf.read(info).decode("utf-8"), target)
        elif info.is_dir():
            os.makedirs(target, exist_ok=True)
        else:
            os.makedirs(os.path.dirname(target), exist_ok=True)
            with zf.open(info) as src, open(target, "wb") as dst:
                dst.write(src.read())
            if mode:
                os.chmod(target, stat.S_IMODE(mode))
`;
  execFileSync("python3", ["-c", pythonScript, archivePath, destinationDir], {
    stdio: "inherit",
  });
}

async function provisionLinuxAndroidNdk(env, home) {
  const cacheRoot = defaultNdkCacheRoot(env, home);
  const finalDir = path.join(cacheRoot, PINNED_LINUX_NDK.release);
  const existing = ndkToolchainBinaries(finalDir, "linux", "x64");
  if (existing) return { ...existing, source: "cache" };

  fs.mkdirSync(cacheRoot, { recursive: true });
  const stageDir = fs.mkdtempSync(
    path.join(cacheRoot, `.${PINNED_LINUX_NDK.release}-stage-`),
  );
  const archivePath = path.join(stageDir, PINNED_LINUX_NDK.archiveName);
  try {
    console.log(
      `Downloading Android NDK ${PINNED_LINUX_NDK.release} into ${finalDir}...`,
    );
    execFileSync(
      "curl",
      [
        "-fsSL",
        "--retry",
        "3",
        "--retry-delay",
        "2",
        "-o",
        archivePath,
        PINNED_LINUX_NDK.url,
      ],
      { stdio: "inherit" },
    );

    const actualSha = await sha256File(archivePath);
    if (actualSha !== PINNED_LINUX_NDK.sha256) {
      throw new Error(
        `Android NDK ${PINNED_LINUX_NDK.release} SHA-256 mismatch: expected ${PINNED_LINUX_NDK.sha256}, got ${actualSha}`,
      );
    }

    extractZip(archivePath, stageDir);
    fs.rmSync(archivePath, { force: true });

    const extractedDir = path.join(stageDir, PINNED_LINUX_NDK.directoryName);
    if (!ndkToolchainBinaries(extractedDir, "linux", "x64")) {
      throw new Error(
        `Extracted Android NDK at ${extractedDir} is missing ${ANDROID_TARGET}${ANDROID_API_LEVEL}-clang or llvm-ar.`,
      );
    }

    try {
      fs.renameSync(extractedDir, finalDir);
    } catch (error) {
      if (
        !["EEXIST", "ENOTEMPTY", "EPERM"].includes(error?.code) ||
        !ndkToolchainBinaries(finalDir, "linux", "x64")
      ) {
        throw error;
      }
    }
  } finally {
    fs.rmSync(stageDir, { recursive: true, force: true });
  }

  const verified = ndkToolchainBinaries(finalDir, "linux", "x64");
  if (!verified) {
    throw new Error(
      `Provisioned Android NDK at ${finalDir} is missing ${ANDROID_TARGET}${ANDROID_API_LEVEL}-clang or llvm-ar.`,
    );
  }
  return { ...verified, source: "cache" };
}

export function cargoCheckEnvironment(toolchain, baseEnv = process.env) {
  return {
    ...baseEnv,
    CC_aarch64_linux_android: toolchain.cc,
    AR_aarch64_linux_android: toolchain.ar,
    CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER: toolchain.cc,
  };
}

export function cargoCheckArguments(extraArgs = []) {
  return [
    "check",
    "--locked",
    "--manifest-path",
    "mobile/src-tauri/Cargo.toml",
    "--target",
    ANDROID_TARGET,
    ...extraArgs,
  ];
}

async function main() {
  const extraArgs = process.argv.slice(2);
  let toolchain = findInstalledAndroidNdk();
  if (!toolchain) {
    if (process.platform === "linux" && process.arch === "x64") {
      toolchain = await provisionLinuxAndroidNdk(process.env, os.homedir());
    } else {
      throw new Error(
        `No Android NDK found for ${process.platform}/${process.arch}. Install the Android NDK (API ${ANDROID_API_LEVEL}+) and set ANDROID_NDK_HOME or ANDROID_HOME.`,
      );
    }
  }

  console.log(
    `Checking dure-mobile for ${ANDROID_TARGET} with Android NDK at ${toolchain.ndkRoot}`,
  );
  const result = spawnSync("cargo", cargoCheckArguments(extraArgs), {
    cwd: REPOSITORY_ROOT,
    env: cargoCheckEnvironment(toolchain, process.env),
    stdio: "inherit",
  });
  if (result.error) throw result.error;
  process.exitCode = result.status ?? 1;
}

if (
  process.argv[1] &&
  path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  await main();
}
