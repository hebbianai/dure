#!/usr/bin/env node
import fs from "node:fs";
import { parseArgs } from "node:util";
import { inspectReleaseBundle } from "./lib/release-bundle-contract.mjs";
import {
  verifyDistributedCopies,
  verifyMacosDistribution,
  verifyReleaseEntitlements,
} from "./lib/macos-distribution-verification.mjs";
import { buildsDictationHelper, verifyDictationHelper } from "./lib/macos-dictation-helper.mjs";
import {
  carriesSessionStarter,
  carriesSharedExecutable,
  verifySessionStarter,
} from "./lib/macos-session-starter.mjs";
import { readEntitlements } from "./lib/macos-provisioning.mjs";

const usage =
  "usage: validate-release-assets.mjs <tauri-bundle-root> <github-output> [--entitlements <file> --profile <checked profile>]";
let options;
try {
  options = parseArgs({
    allowPositionals: true,
    options: { entitlements: { type: "string" }, profile: { type: "string" } },
  });
} catch {
  console.error(usage);
  process.exit(2);
}
const [bundleRoot, githubOutput] = options.positionals;
const { entitlements, profile } = options.values;
// A release signed with the keychain entitlement names both; one without it
// names neither and is held to carrying none (#1441).
if (!bundleRoot || !githubOutput || Boolean(entitlements) !== Boolean(profile)) {
  console.error(usage);
  process.exit(2);
}

try {
  const assets = inspectReleaseBundle(bundleRoot);
  verifyMacosDistribution(assets, process.env.APPLE_SIGNING_IDENTITY);
  verifyDistributedCopies(assets, process.env.APPLE_SIGNING_IDENTITY);
  verifyReleaseEntitlements(
    assets,
    profile ? { entitlements: readEntitlements(entitlements), profilePath: profile } : null,
  );
  // The release builds in the source it was asked for, which is also here.
  verifyDictationHelper(assets.app, { expected: buildsDictationHelper(process.cwd()) });
  verifySessionStarter(assets.app, {
    expected: carriesSessionStarter(process.cwd()),
    sharedExecutable: carriesSharedExecutable(process.cwd()),
    sourceRoot: process.cwd(),
    identity: process.env.APPLE_SIGNING_IDENTITY,
  });
  fs.appendFileSync(
    githubOutput,
    [`dmg=${assets.dmg}`, `tarball=${assets.tarball}`, `sig=${assets.signature}`].join(
      "\n",
    ) + "\n",
  );
  console.log(`release bundle verified: ${assets.app}`);
} catch (error) {
  console.error(error instanceof Error ? error.message : String(error));
  process.exitCode = 1;
}
