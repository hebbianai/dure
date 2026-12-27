import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { artifactDigest } from "../../cli/lib/dure-cli-channel-launcher.mjs";

/** An installed channel version with a verified launcher payload, as
 * `dure install` lays it out, around a placeholder `bin/dure.mjs`. */
export function writeLauncherVersion({ buildId, executable, installRoot, packageVersion = "0.1.4" }) {
  const versionRoot = path.join(installRoot, "versions", buildId);
  const binaryRoot = path.join(versionRoot, "bin");
  const libraryRoot = path.join(binaryRoot, "lib");
  fs.mkdirSync(libraryRoot, { recursive: true });
  const scriptPath = path.join(binaryRoot, "dure.mjs");
  fs.writeFileSync(scriptPath, "#!/usr/bin/env node\n", { mode: 0o755 });
  if (process.platform !== "win32") fs.symlinkSync("dure.mjs", path.join(binaryRoot, "dure"));
  fs.copyFileSync(
    fileURLToPath(new URL("../../cli/lib/dure-cli-channel-launcher.mjs", import.meta.url)),
    path.join(libraryRoot, "dure-cli-channel-launcher.mjs"),
  );
  const executablePath = fs.realpathSync.native(executable);
  const executableDigest = crypto
    .createHash("sha256")
    .update(fs.readFileSync(executablePath))
    .digest("hex");
  const metadata = {
    schemaVersion: 3,
    buildId,
    packageVersion,
    sourceDigest: crypto.createHash("sha256").update(buildId).digest("hex"),
    command: "dure",
    controlPlaneCommand:
      process.platform === "win32"
        ? "dure-control-plane.exe"
        : "dure-control-plane",
    compatibilityCommands: ["hebbian-ade", "hebbian-ide"],
    bundle: {
      schemaVersion: 2,
      artifactDigest: artifactDigest(versionRoot),
      app: { schemaVersion: 1, channel: "stable" },
      controlPlane: { buildId: "dure-control-plane/v1-test" },
      orchestration: {},
      hmux: {
        schemaVersion: 1,
        channel: "stable",
        buildId: "hmux-test-v1",
        executablePath,
        executableDigest,
        runtimeExecutablePath: executablePath,
        runtimeExecutableDigest: executableDigest,
      },
    },
  };
  fs.writeFileSync(
    path.join(versionRoot, "install.json"),
    `${JSON.stringify(metadata)}\n`,
  );
  return { scriptPath, versionRoot };
}

/** Points the channel's `current`, launcher and command at `versionRoot`. */
export function selectLauncherVersion({ commandDirectory, installRoot, versionRoot }) {
  const current = path.join(installRoot, "current");
  const launcher = path.join(installRoot, "launcher", "dure.mjs");
  const command = path.join(commandDirectory, "dure");
  fs.mkdirSync(path.dirname(launcher), { recursive: true });
  fs.mkdirSync(commandDirectory, { recursive: true });
  fs.rmSync(current, { force: true });
  if (process.platform === "win32") fs.symlinkSync(versionRoot, current, "junction");
  else fs.symlinkSync(path.relative(installRoot, versionRoot), current);
  fs.copyFileSync(
    path.join(versionRoot, "bin", "lib", "dure-cli-channel-launcher.mjs"),
    launcher,
  );
  if (process.platform !== "win32") fs.chmodSync(launcher, 0o755);
  fs.rmSync(command, { force: true });
  if (process.platform === "win32") fs.copyFileSync(launcher, command);
  else fs.symlinkSync(launcher, command);
  return { command, launcher };
}
