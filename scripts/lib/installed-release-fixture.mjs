// A Dure release as `dure install` lays it out under `<install root>/versions`,
// small enough to make several of, and whole enough to pass the CLI's own
// check of an installed release.

import { createHash } from "node:crypto";
import { cpSync, mkdirSync, renameSync, symlinkSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { artifactDigest } from "../../cli/lib/dure-cli-channel-launcher.mjs";

const sha256 = (value) => createHash("sha256").update(value).digest("hex");

/** Writes release `version` and returns its id, `<version>+<digest>`.
 * `hmuxBuild` is the build id compiled into its Hmux, which its sessions name,
 * `controlPlane` what its control plane does, in shell, and `cli` a folder with
 * the real CLI, for a release whose `dure` runs. */
export function writeInstalledRelease(
  installRoot,
  version,
  { channel = "stable", hmuxBuild = `${version}+c0ffee000000`, controlPlane = "", cli } = {},
) {
  const staging = join(installRoot, "versions", "staging");
  const bin = join(staging, "bin");
  mkdirSync(join(bin, "lib"), { recursive: true });
  const program = (name) => {
    const does = name === "dure-control-plane" ? controlPlane : "";
    const contents = `#!/bin/sh\n# ${name} ${version}, Hmux ${hmuxBuild}\n${does}`;
    writeFileSync(join(bin, name), contents, { mode: 0o755 });
    return sha256(contents);
  };
  for (const name of ["dure.mjs", "dure-control-plane", "node"]) program(name);
  if (cli) cpSync(cli, bin, { recursive: true });
  symlinkSync("dure.mjs", join(bin, "dure"));
  for (const alias of ["hebbian-ade", "hebbian-ide"]) symlinkSync("dure", join(bin, alias));
  const bundle = {
    artifactDigest: undefined,
    app: { schemaVersion: 2, channel, sourceRevision: sha256(version).slice(0, 40) },
    controlPlane: { buildId: "dure-control-plane/v1-fixture" },
    orchestration: { digest: sha256("orchestration") },
    hmux: {
      schemaVersion: 2,
      channel,
      buildId: `release-${sha256(version).slice(0, 40)}`,
      executablePath: "bin/hmux",
      executableDigest: program("hmux"),
      runtimeExecutablePath: "bin/hmux-runtime",
      runtimeExecutableDigest: program("hmux-runtime"),
    },
  };
  bundle.artifactDigest = artifactDigest(staging);
  const sourceDigest = createHash("sha256")
    .update("dure-cli-stabilized-snapshot-v3\0")
    .update(JSON.stringify({ schemaVersion: 3, packageVersion: version, ...bundle }))
    .update("\0")
    .digest("hex");
  const id = `${version}+${sourceDigest.slice(0, 16)}`;
  writeFileSync(
    join(staging, "install.json"),
    `${JSON.stringify({
      schemaVersion: 3,
      buildId: id,
      packageVersion: version,
      sourceDigest,
      command: "dure",
      controlPlaneCommand: "dure-control-plane",
      compatibilityCommands: ["hebbian-ade", "hebbian-ide"],
      bundle: { schemaVersion: 2, ...bundle },
    })}\n`,
  );
  renameSync(staging, join(installRoot, "versions", id));
  return id;
}

/** The MCP entry an install of the release in `bin` writes for `provider`. */
export function relayEntry(provider, bin) {
  return {
    type: "stdio",
    command: `${bin}/dure-control-plane`,
    args: [
      "mcp-stdio-relay", "--node", `${bin}/node`, "--worker", `${bin}/lib/orchestration-mcp-server.mjs`,
      "--catalogue", `${bin}/orchestration-mcp-catalogue.json`,
      "--receipt-json", JSON.stringify({ schemaVersion: 1, provider, version: basename(dirname(bin)) }),
    ],
  };
}
