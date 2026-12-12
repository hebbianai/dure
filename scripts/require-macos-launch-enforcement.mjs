#!/usr/bin/env node
// Refuses to let a Mac vouch for an app's start when it doesn't enforce
// restricted entitlements (#1441). An app whose provisioning profile the
// system refuses is stopped at launch, and the release's launch check relies
// on that. So an ad-hoc probe that claims the release's entitlements with no
// profile at all must be stopped here first. Logs the Mac's System Integrity
// Protection status either way.
//
//   require-macos-launch-enforcement.mjs     (from a checkout of the repository)
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { enforcementCases, runProbeCases } from "./lib/macos-keychain-probe.mjs";
import {
	keychainGroup,
	readEntitlements,
	RELEASE_BUNDLE_IDENTIFIER,
	RELEASE_ENTITLEMENTS,
} from "./lib/macos-provisioning.mjs";

const csrutil = spawnSync("csrutil", ["status"], { encoding: "utf8" });
const integrity = (csrutil.stdout || csrutil.stderr || "csrutil gave no answer").trim();
console.log(integrity);
const workDir = fs.mkdtempSync(path.join(process.env.RUNNER_TEMP || os.tmpdir(), "dure-launch-enforcement-"));
try {
	const entitlementsPath = path.resolve(RELEASE_ENTITLEMENTS);
	const problems = runProbeCases(enforcementCases(keychainGroup(readEntitlements(entitlementsPath))), {
		workDir,
		bundleIdentifier: RELEASE_BUNDLE_IDENTIFIER,
		entitlementsPath,
	});
	if (problems.length > 0) {
		throw new Error(
			`macos_launch_enforcement_missing: this Mac starts an app that claims restricted entitlements without a profile, so an app starting here proves nothing about its own profile (${integrity}): ${problems.join("; ")}`,
		);
	}
	const version = spawnSync("sw_vers", ["-productVersion"], { encoding: "utf8" }).stdout.trim();
	console.log(`macOS ${version} stops an app whose restricted entitlements no profile authorizes.`);
} catch (error) {
	console.error(error instanceof Error ? error.message : String(error));
	process.exitCode = 1;
} finally {
	fs.rmSync(workDir, { recursive: true, force: true });
}
