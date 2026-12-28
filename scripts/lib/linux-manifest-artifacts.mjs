// Also used from a sparse checkout of the workflow commit on each builder.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { takeRunArtifact } from "./run-artifact.mjs";

export async function takeBackends(directory, version, targets) {
  await Promise.all(targets.map(async ({ arch }) => {
    const files = await takeRunArtifact({
      name: `linux-packages-v${version}-backend-${arch}`,
      directory: path.join(directory, arch),
      jobName: new RegExp(`/ Linux package \\(${arch}\\)$`),
      duringBuild: true,
      timeoutMs: 270 * 60_000,
    });
    fs.renameSync(files, path.join(directory, arch));
  }));
}

export function stageSignature(source, version) {
  const file = path.join(version, "install.json.sig");
  fs.copyFileSync(source, file, fs.constants.COPYFILE_EXCL);
  const { mtime } = fs.statSync(path.join(version, "install.json"));
  fs.utimesSync(file, mtime, mtime);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const files = await takeRunArtifact({
    name: `${process.env.ARTIFACT_PREFIX}-signatures`,
    jobName: /^linux-manifests$/,
    directory: path.join(process.env.RUNNER_TEMP, "signatures"),
    timeoutMs: 20 * 60_000,
    pollMs: 15_000,
  });
  stageSignature(path.join(files, `${process.argv[2]}.sig`), "src-tauri/resources/dure-cli/current");
}
