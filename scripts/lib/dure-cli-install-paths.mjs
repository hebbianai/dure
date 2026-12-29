import { join, resolve } from "node:path";

export function resolveBuiltDureControlPlane({
  cargoTargetDirectory,
  command,
  repositoryRoot,
}) {
  const trimmed = cargoTargetDirectory?.trim();
  const targetRoot = trimmed
    ? resolve(repositoryRoot, trimmed)
    : join(repositoryRoot, "crates", "dure-app", "target");
  return join(targetRoot, "release", command);
}
