// Also used from a sparse checkout of the workflow commit on each builder.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { takeRunArtifact } from "./run-artifact.mjs";

// Only this attempt can supply signing inputs. Each signer takes just
// its own architecture, even when the other builder is still queued.
export async function takeBackend(directory, version, arch, options = {}) {
  const files = await takeRunArtifact({
    ...options,
    name: `linux-packages-v${version}-backend-${arch}-${process.env.GITHUB_RUN_ATTEMPT}`,
    directory: path.join(directory, arch),
    jobName: new RegExp(`/ Linux package \\(${arch}\\)$`),
    duringBuild: true,
    timeoutMs: 270 * 60_000,
  });
  fs.renameSync(files, path.join(directory, arch));
}

export function stageSignature(source, version) {
  const file = path.join(version, "install.json.sig");
  fs.copyFileSync(source, file, fs.constants.COPYFILE_EXCL);
  const { mtime } = fs.statSync(path.join(version, "install.json"));
  fs.utimesSync(file, mtime, mtime);
}

export async function takeSignature(arch, version, options = {}) {
  const files = await takeRunArtifact({
    ...options,
    name: `${process.env.ARTIFACT_PREFIX}-signature-${arch}`,
    jobName: new RegExp(`^linux-manifests \\(${arch}\\)$`),
    directory: path.join(process.env.RUNNER_TEMP, "signatures"),
    timeoutMs: 20 * 60_000,
    pollMs: 15_000,
  });
  stageSignature(path.join(files, `${arch}.sig`), version);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  await takeSignature(process.argv[2], "src-tauri/resources/dure-cli/current");
}
