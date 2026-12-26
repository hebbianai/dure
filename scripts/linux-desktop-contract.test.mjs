import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, test } from "vitest";

const repositoryRoot = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "..",
);
const read = (relativePath) =>
  fs.readFileSync(path.join(repositoryRoot, relativePath), "utf8");
const json = (relativePath) => JSON.parse(read(relativePath));

describe("Linux desktop configuration boundary", () => {
  const common = json("src-tauri/tauri.conf.json");
  const linux = json("src-tauri/tauri.linux.conf.json");
  const macos = json("src-tauri/tauri.macos.conf.json");

  test("keeps macOS-only window behavior out of the common configuration", () => {
    const window = common.app.windows[0];
    expect(window).not.toHaveProperty("titleBarStyle");
    expect(window).not.toHaveProperty("hiddenTitle");
    expect(window).not.toHaveProperty("backgroundThrottling");
    expect(window).not.toHaveProperty("transparent");
    expect(common.bundle).not.toHaveProperty("targets");
  });

  test("preserves the shipped macOS bundle and window contract", () => {
    expect(macos.bundle.targets).toEqual(["app", "dmg"]);
    expect(macos.app.windows[0]).toMatchObject({
      titleBarStyle: "Overlay",
      hiddenTitle: true,
      backgroundThrottling: "disabled",
      transparent: true,
      dragDropEnabled: false,
    });
  });

  // The hosted packaging build holds no updater key. The release workflow's
  // protected signing job signs these exact files afterwards.
  test("bundles AppImage and Debian packages without signing them during the build", () => {
    expect(linux.bundle.targets).toEqual(["deb", "appimage"]);
    expect(linux.bundle.createUpdaterArtifacts).toBe(false);
  });

  // The Hmux sidecars, Linux SSH host runtimes and checkout helper come from
  // the supply that `linux-desktop-supply.mjs stage` places first;
  // the build itself stages the frontend and the Dure CLI payload.
  test("builds the frontend and the Dure CLI before bundling, never the macOS-only stages", () => {
    const scripts = json("package.json").scripts;
    expect(linux.build.beforeBuildCommand).toBe(
      "pnpm build:linux && node scripts/run-with-build-storage.mjs cli -- node scripts/stage-dure-cli.mjs",
    );
    expect(scripts["build:linux"]).toBe("pnpm typecheck && pnpm build:frontend");
    expect(scripts["app:linux:build:implementation"]).toContain(
      'node scripts/linux-desktop-supply.mjs stage "$DURE_LINUX_SUPPLY_DIR"',
    );
    // linuxdeploy rewrites the static Hmux executables inside the AppImage,
    // and Tauri's own copies cannot carry the CLI payload's links.
    expect(scripts["app:linux:build:implementation"]).toMatch(
      /tauri build --bundles deb,appimage && node scripts\/linux-release-packages\.mjs finish src-tauri\/target\/release\/bundle "\$\(uname -m\)"$/,
    );
    expect(read(".github/workflows/linux-desktop-build.yml")).toContain(
      'node scripts/linux-release-packages.mjs finish src-tauri/target/release/bundle "${{ matrix.arch }}"',
    );
  });

  // The Debian package puts the app executable on every user's PATH, where
  // `dure` must stay the Dure CLI command the app installs.
  test("keeps the dure command for the Dure CLI on Linux", () => {
    expect(linux.mainBinaryName).toBe("dure-desktop");
    expect(common).not.toHaveProperty("mainBinaryName");
    expect(macos).not.toHaveProperty("mainBinaryName");
  });

  // tauri-build validates raw Cargo commands against the common configuration
  // and dependency declaration; it does not merge the macOS overlay in that
  // path. Both inputs therefore stay common even though the implementation is
  // cfg-gated on macOS.
  test("keeps the raw Cargo feature contract aligned with Tauri config", () => {
    const cargo = read("src-tauri/Cargo.toml");
    const commonDependencies = cargo
      .split("\n[dependencies]\n")[1]
      .split("\n[")[0];
    const privateApiDependencies =
      cargo.match(
        /tauri = \{ version = "2", features = \["macos-private-api"\] \}/g,
      ) ?? [];
    const macosDependencies = cargo
      .split('\n[target.\'cfg(target_os = "macos")\'.dependencies]\n')[1]
      .split("\n[")[0];

    expect(common.app.macOSPrivateApi).toBe(true);
    expect(macos.app).not.toHaveProperty("macOSPrivateApi");
    expect(commonDependencies).toContain(
      'tauri = { version = "2", features = ["macos-private-api"] }',
    );
    expect(privateApiDependencies).toHaveLength(1);
    expect(macosDependencies).not.toContain("tauri =");
  });

  // `tauri build` writes the configuration's allowlist features into every
  // `tauri` dependency line before its beforeBuildCommand, so a line without
  // them changes Cargo.toml and the Dure CLI staging refuses the checkout.
  test("names the allowlist feature on every tauri dependency line, as tauri build writes it", () => {
    const tauriLines = read("src-tauri/Cargo.toml")
      .split(/\n(?=\[)/)
      .filter((section) => /^\[(?:target\.[^\]]*\.)?dependencies\]/.test(section))
      .flatMap((section) => section.split("\n").filter((line) => line.startsWith("tauri = ")));

    expect(common.app.macOSPrivateApi).toBe(true);
    expect(tauriLines.length).toBeGreaterThan(1);
    for (const line of tauriLines) {
      expect(line).toMatch(/features = \[[^\]]*"macos-private-api"/);
    }
  });
});

describe("Linux desktop build gate", () => {
  const doctor = read("scripts/qa/linux-desktop-doctor.sh");

  test("checks the additional Secret Service and Tauri native dependencies", () => {
    for (const dependency of [
      "dbus-1",
      "gtk+-3.0",
      "webkit2gtk-4.1",
      "ayatana-appindicator3-0.1",
      "librsvg-2.0",
    ]) {
      expect(doctor).toContain(dependency);
    }
    expect(doctor).toContain("libdbus-1-dev");
    expect(doctor).toContain("libwebkit2gtk-4.1-dev");
    // Dictation: the microphone's headers, and what builds whisper.cpp.
    for (const dependency of ["alsa", "libasound2-dev", "cmake", "libclang-dev"]) {
      expect(doctor).toContain(dependency);
    }
    // The AppImage bundler copies xdg-open into the image.
    expect(doctor).toContain("xdg-open");
    expect(doctor).toContain("xdg-utils");
  });
});
