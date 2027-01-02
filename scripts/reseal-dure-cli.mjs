#!/usr/bin/env node
// Signing changes a program. The packaged command line lists what its programs were
// before, and the app refuses to install it, and so the backend, when they differ.
// This writes the lists anew and renames the version after them. On macOS,
// install-dure-cli.mjs signs before it writes them. The job that signs for Windows
// gets the finished package, and runs this from the commit that it was built from.
import { createHash } from "node:crypto";
import { existsSync, readdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import {
  artifactDigest, INSTALL_SIGNATURE, sourceIdentityDigest, writeArtifactManifest,
} from "../cli/lib/dure-cli-channel-launcher.mjs";
import { programName } from "../cli/lib/installed-paths.mjs";

const [folder, ...others] = process.argv.slice(2);
if (!folder || others.length) throw new Error("usage: reseal-dure-cli.mjs <packaged dure-cli folder>");
const versions = join(resolve(folder), "versions");
const [name, ...more] = readdirSync(versions);
if (!name || more.length) throw new Error(`${versions} must hold one version`);
const version = join(versions, name);
if (existsSync(join(version, INSTALL_SIGNATURE))) throw new Error(`${INSTALL_SIGNATURE} vouches for the package as it was`);

// Signing changes no program's version, so none is started here to ask for it.
const digest = (file) => createHash("sha256").update(readFileSync(join(version, "bin", programName(file)))).digest("hex");
const list = join(version, "install.json");
const install = JSON.parse(readFileSync(list, "utf8"));
writeArtifactManifest(version);
Object.assign(install.bundle, {
  artifactDigest: artifactDigest(version),
  controlPlane: { ...install.bundle.controlPlane, digest: digest("dure-control-plane") },
  hmux: {
    ...install.bundle.hmux,
    executableDigest: digest("hmux"),
    runtimeExecutableDigest: digest("hmux-runtime"),
  },
});
install.sourceDigest = sourceIdentityDigest(install);
install.buildId = `${install.packageVersion}+${install.sourceDigest.slice(0, 16)}`;
writeFileSync(list, `${JSON.stringify(install, null, 2)}\n`);
renameSync(version, join(versions, install.buildId));
console.log(install.buildId);
