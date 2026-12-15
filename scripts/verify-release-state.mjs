#!/usr/bin/env node
// The release's first gate: the tag (vX.Y.Z) must match the five version files exactly.
// Usage: node scripts/verify-release-state.mjs v0.2.0
import { readUnifiedVersion } from "./lib/release-version.mjs";

const tag = process.argv[2] ?? "";
const match = tag.match(/^v(\d+\.\d+\.\d+)$/);
if (!match) {
  console.error(`usage: verify-release-state.mjs v<semver> (got: ${tag || "<none>"})`);
  process.exit(2);
}

const version = readUnifiedVersion();
if (version !== match[1]) {
  console.error(`tag ${tag} does not match the source version ${version}`);
  process.exit(1);
}
console.log(`release state ok: ${tag} == ${version} (5 files)`);
