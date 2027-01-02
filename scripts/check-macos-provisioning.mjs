#!/usr/bin/env node
// Decides whether the macOS release signs its main executable with the
// keychain entitlement, and refuses, before anything is built, a provisioning
// profile that could ship an app the system won't start (#1441). The profile
// must authorize src-tauri/macos-release.entitlements (from the working
// directory, the release's source) for this team and signing certificate with
// a year left. On this runner, a throwaway bundle signed the same way must get
// its access group, and the same bundle without the profile must be stopped at
// launch: a runner that starts it would vouch for nothing. Logs the runner's
// System Integrity Protection status beside the result.
//
//   check-macos-provisioning.mjs
//   check-macos-provisioning.mjs --switch-only
//     Before the tag exists, reads no secret: only refuses a value of
//     DURE_RELEASE_ENTITLEMENTS that is neither on nor off.
//
// Environment: APPLE_PROVISIONING_PROFILE (base64 of the Developer ID
// profile; empty means none), APPLE_SIGNING_IDENTITY, DURE_RELEASE_ENTITLEMENTS
// (the switch) and RUNNER_TEMP. Writes the decision to GITHUB_STEP_SUMMARY and
// `entitled=true|false` to GITHUB_OUTPUT, with `entitlements=` and the decoded
// `profile=` when entitled.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { releaseCases, runProbeCases, systemIntegrityStatus } from "./lib/macos-keychain-probe.mjs";
import {
	keychainGroup,
	provisioningProblems,
	provisioningRefusal,
	readEntitlements,
	readProvisioningProfile,
	RELEASE_BUNDLE_IDENTIFIER,
	RELEASE_ENTITLEMENTS,
	releaseEntitlementMode,
} from "./lib/macos-provisioning.mjs";
import { developerIdTeam } from "./lib/macos-signing-readiness.mjs";


/** The SHA-1 of the codesigning identity named `identity`, as the keychain
 * lists it. */
function identityCertificate(identity) {
	const listed = execFileSync("security", ["find-identity", "-v", "-p", "codesigning"], {
		encoding: "utf8",
	});
	for (const match of listed.matchAll(/^\s*\d+\)\s+([0-9A-F]{40})\s+"([^"]+)"\s*$/gm)) {
		if (match[2] === identity) return match[1];
	}
	throw new Error("macos_provisioning_identity_missing: APPLE_SIGNING_IDENTITY is not in this runner's keychains");
}

function append(variable, line) {
	if (process.env[variable]) fs.appendFileSync(process.env[variable], `${line}\n`);
}

function main(args) {
	const switchOnly = args.length === 1 && args[0] === "--switch-only";
	if (args.length > 0 && !switchOnly) {
		throw new Error("usage: check-macos-provisioning.mjs [--switch-only]");
	}
	const encoded = switchOnly ? "" : (process.env.APPLE_PROVISIONING_PROFILE ?? "").trim();
	const mode = releaseEntitlementMode({
		profileConfigured: encoded.length > 0,
		switchValue: process.env.DURE_RELEASE_ENTITLEMENTS ?? "",
	});
	if (switchOnly) {
		console.log(`DURE_RELEASE_ENTITLEMENTS is ${process.env.DURE_RELEASE_ENTITLEMENTS || "unset"}.`);
		return;
	}
	if (!mode.entitled) {
		console.log(mode.summary);
		append("GITHUB_STEP_SUMMARY", mode.summary);
		append("GITHUB_OUTPUT", "entitled=false");
		return;
	}

	const identity = process.env.APPLE_SIGNING_IDENTITY;
	const team = developerIdTeam(identity);
	if (!team) throw new Error("macos_distribution_developer_id_required");
	const entitlementsPath = path.resolve(RELEASE_ENTITLEMENTS);
	const entitlements = readEntitlements(entitlementsPath);
	const temp = fs.mkdtempSync(path.join(process.env.RUNNER_TEMP || os.tmpdir(), "dure-provisioning-"));
	const profilePath = path.join(temp, "embedded.provisionprofile");
	fs.writeFileSync(profilePath, Buffer.from(encoded, "base64"));
	let profile;
	try {
		profile = readProvisioningProfile(profilePath, path.join(temp, "profile.plist"));
	} catch (error) {
		// It names what couldn't be read and how: never a profile judged on
		// values it doesn't hold.
		throw new Error(provisioningRefusal([error instanceof Error ? error.message : String(error)]));
	}
	const request = { profile, team, bundleIdentifier: RELEASE_BUNDLE_IDENTIFIER, entitlements, now: new Date() };
	const problems = provisioningProblems(request);
	if (problems.length === 0) {
		problems.push(...provisioningProblems({ ...request, certificate: identityCertificate(identity) }));
	}
	if (problems.length === 0) {
		const workDir = path.join(temp, "probe");
		problems.push(
			...runProbeCases(releaseCases(keychainGroup(entitlements)), {
				workDir,
				bundleIdentifier: RELEASE_BUNDLE_IDENTIFIER,
				identity,
				profilePath,
				entitlementsPath,
				reportItem({ passed, lines }) {
					const title = `Temporary keychain item: ${passed ? "passed" : "failed"} (report only)`;
					console.log([title, ...lines].join("\n"));
					append("GITHUB_STEP_SUMMARY", [title, ...lines.map((line) => "- " + line)].join("\n"));
				},
			}),
		);
		fs.rmSync(workDir, { recursive: true, force: true });
	}
	if (problems.length > 0) throw new Error(provisioningRefusal(problems));
	console.log(
		`The profile authorizes ${Object.keys(entitlements).join(", ")} for ${team}.${RELEASE_BUNDLE_IDENTIFIER} until ${profile.expiration.toISOString().slice(0, 10)}, and the access group answered on this runner.`,
	);
	const integrity = systemIntegrityStatus();
	console.log(integrity);
	console.log(mode.summary);
	append("GITHUB_STEP_SUMMARY", `${mode.summary}\n\nOn the build host: ${integrity}`);
	append("GITHUB_OUTPUT", ["entitled=true", `entitlements=${entitlementsPath}`, `profile=${profilePath}`].join("\n"));
}

try {
	main(process.argv.slice(2));
} catch (error) {
	const message = error instanceof Error ? error.message : String(error);
	console.error(message);
	append("GITHUB_STEP_SUMMARY", message);
	process.exitCode = 1;
}
