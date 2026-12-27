import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import {
  ANDROID_API_LEVEL,
  ANDROID_TARGET,
  cargoCheckArguments,
  cargoCheckEnvironment,
  compareNdkVersionNamesDesc,
  findInstalledAndroidNdk,
  ndkHostTag,
  PINNED_LINUX_NDK,
} from "./mobile-rust-android.mjs";

const tempDirs = [];

function makeTempDir() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "dure-android-ndk-test-"));
  tempDirs.push(dir);
  return dir;
}

function createFakeNdk(root, hostTag = "linux-x86_64", win32 = false) {
  const binDir = path.join(root, "toolchains", "llvm", "prebuilt", hostTag, "bin");
  fs.mkdirSync(binDir, { recursive: true });
  const cc = path.join(
    binDir,
    `${ANDROID_TARGET}${ANDROID_API_LEVEL}-clang${win32 ? ".cmd" : ""}`,
  );
  const ar = path.join(binDir, `llvm-ar${win32 ? ".exe" : ""}`);
  fs.writeFileSync(cc, "");
  fs.writeFileSync(ar, "");
  return { root, binDir, cc, ar };
}

afterEach(() => {
  while (tempDirs.length > 0) {
    fs.rmSync(tempDirs.pop(), { recursive: true, force: true });
  }
});

describe("mobile-rust Android compile check", () => {
  it("maps supported hosts to NDK prebuilt directory tags", () => {
    expect(ndkHostTag("linux", "x64")).toBe("linux-x86_64");
    expect(ndkHostTag("darwin", "arm64")).toBe("darwin-x86_64");
    expect(ndkHostTag("darwin", "x64")).toBe("darwin-x86_64");
    expect(ndkHostTag("win32", "x64")).toBe("windows-x86_64");
    expect(ndkHostTag("linux", "arm64")).toBeNull();
  });

  it("prefers explicit NDK environment variables over SDK and cache directories", () => {
    const root = makeTempDir();
    const latest = createFakeNdk(path.join(root, "latest"));
    const home = createFakeNdk(path.join(root, "home"));
    const sdk = path.join(root, "sdk");
    createFakeNdk(path.join(sdk, "ndk", "28.0.12433566"));

    const found = findInstalledAndroidNdk({
      env: {
        ANDROID_NDK_LATEST_HOME: latest.root,
        ANDROID_NDK_HOME: home.root,
        ANDROID_HOME: sdk,
        DURE_ANDROID_NDK_CACHE_ROOT: path.join(root, "cache"),
      },
      platform: "linux",
      arch: "x64",
      home: path.join(root, "empty-home"),
    });

    expect(found).toMatchObject({
      ndkRoot: latest.root,
      cc: latest.cc,
      ar: latest.ar,
      source: "ANDROID_NDK_LATEST_HOME",
    });
  });

  it("selects the newest valid NDK version under ANDROID_HOME/ndk", () => {
    const root = makeTempDir();
    const sdk = path.join(root, "sdk");
    createFakeNdk(path.join(sdk, "ndk", "26.3.11579264"));
    const newest = createFakeNdk(path.join(sdk, "ndk", "27.3.13750724"));
    // Incomplete newer version folder without clang binaries must be skipped.
    fs.mkdirSync(path.join(sdk, "ndk", "29.0.1"), { recursive: true });

    const found = findInstalledAndroidNdk({
      env: {
        ANDROID_HOME: sdk,
        DURE_ANDROID_NDK_CACHE_ROOT: path.join(root, "cache"),
      },
      platform: "linux",
      arch: "x64",
      home: path.join(root, "empty-home"),
    });

    expect(found).toMatchObject({
      ndkRoot: newest.root,
      cc: newest.cc,
      ar: newest.ar,
    });
  });

  it("sorts NDK version directories numerically rather than lexicographically", () => {
    const sorted = ["26.3.1", "27.10.0", "27.3.13750724", "9.0.0"].sort(
      compareNdkVersionNamesDesc,
    );
    expect(sorted).toEqual(["27.10.0", "27.3.13750724", "26.3.1", "9.0.0"]);
  });

  it("falls back to the cached pinned NDK when no system NDK is present", () => {
    const root = makeTempDir();
    const cacheRoot = path.join(root, "cache");
    const cached = createFakeNdk(path.join(cacheRoot, PINNED_LINUX_NDK.release));

    const found = findInstalledAndroidNdk({
      env: { DURE_ANDROID_NDK_CACHE_ROOT: cacheRoot },
      platform: "darwin",
      arch: "arm64",
      home: path.join(root, "empty-home"),
      systemSdkNdkRoots: [],
    });
    // darwin looks for darwin-x86_64, so linux-x86_64 cache must not match there.
    expect(found).toBeNull();

    const linuxFound = findInstalledAndroidNdk({
      env: { DURE_ANDROID_NDK_CACHE_ROOT: cacheRoot },
      platform: "linux",
      arch: "x64",
      home: path.join(root, "empty-home"),
      systemSdkNdkRoots: [],
    });
    expect(linuxFound).toMatchObject({
      ndkRoot: cached.root,
      cc: cached.cc,
      ar: cached.ar,
      source: "cache",
    });
  });

  it("builds the exact locked cargo check command and NDK compiler environment", () => {
    expect(cargoCheckArguments()).toEqual([
      "check",
      "--locked",
      "--manifest-path",
      "mobile/src-tauri/Cargo.toml",
      "--target",
      "aarch64-linux-android",
    ]);
    expect(cargoCheckArguments(["--message-format=short"])).toContain(
      "--message-format=short",
    );

    const env = cargoCheckEnvironment(
      { cc: "/ndk/bin/aarch64-linux-android24-clang", ar: "/ndk/bin/llvm-ar" },
      { PATH: "/usr/bin" },
    );
    expect(env).toEqual({
      PATH: "/usr/bin",
      CC_aarch64_linux_android: "/ndk/bin/aarch64-linux-android24-clang",
      AR_aarch64_linux_android: "/ndk/bin/llvm-ar",
      CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER:
        "/ndk/bin/aarch64-linux-android24-clang",
    });
  });
});
