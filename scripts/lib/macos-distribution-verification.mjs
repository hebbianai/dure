import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { isDeepStrictEqual } from "node:util";
import { developerIdTeam } from "./macos-signing-readiness.mjs";
import { machOExecutablesUnder, verifyMacosAppCode } from "./macos-executable-signing.mjs";

function systemCheck(stage, command, args) {
	const result = spawnSync(command, args, { encoding: "utf8" });
	if (result.error || result.status !== 0) {
		throw new Error(
			`macos_distribution_${stage}_failed: ${result.error?.message ?? result.stderr ?? result.stdout}`,
		);
	}
	return `${result.stdout}\n${result.stderr}`;
}

/** Read-only Apple acceptance, separate from updater-archive signing.
 * Tauri notarizes/staples the app before packing it, then signs the DMG. */
export function verifyMacosDistribution(assets, identity, check = systemCheck) {
	const team = developerIdTeam(identity);
	if (!team) throw new Error("macos_distribution_developer_id_required");
	// Apple TN3127: bind the Apple-issued Developer ID leaf to the selected team.
	const requirement = `=anchor apple generic and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = "${team}"`;
	verifyMacosAppCode(assets.app, identity, check);
	check("app_ticket", "xcrun", ["stapler", "validate", assets.app]);
	check("app_gatekeeper", "spctl", [
		"--assess", "--type", "execute", "--verbose=2", assets.app,
	]);
	check("dmg_signature", "codesign", [
		"--verify", "--strict", "--test-requirement", requirement, assets.dmg,
	]);
	return Object.freeze({ appSignature: true, hardenedRuntime: true, appTicket: true, gatekeeper: true, dmgSignature: true });
}

/** The entitlements in `file`'s code signature, as plain values; for a
 * bundle, its main executable's. */
export function signedEntitlements(file) {
	const shown = spawnSync("codesign", ["--display", "--entitlements", "-", "--xml", file], { encoding: "utf8" });
	if (shown.error || shown.status !== 0) {
		throw new Error(`macos_distribution_entitlements_failed: ${shown.error?.message ?? shown.stderr}`);
	}
	if (shown.stdout.trim() === "") return {};
	const json = spawnSync("plutil", ["-convert", "json", "-o", "-", "-"], { input: shown.stdout, encoding: "utf8" });
	if (json.error || json.status !== 0) {
		throw new Error(`macos_distribution_entitlements_unreadable: ${json.error?.message ?? json.stderr}`);
	}
	return JSON.parse(json.stdout);
}

/** The keychain entitlement (#1441) is on the main executable and nowhere
 * else in the bundle, with the profile the release checked embedded beside
 * it. A release without it carries no entitlements and no profile, as before.
 * `expected` is `{ entitlements, profilePath }`, or null for that release. */
export function verifyReleaseEntitlements(assets, expected, readEntitlements = signedEntitlements) {
	const claimed = expected?.entitlements ?? {};
	const main = readEntitlements(assets.executable);
	if (!isDeepStrictEqual(main, claimed)) {
		throw new Error(
			`macos_distribution_entitlements_drift: the main executable claims ${JSON.stringify(main)}, expected ${JSON.stringify(claimed)}`,
		);
	}
	const embedded = path.join(assets.app, "Contents", "embedded.provisionprofile");
	if (!expected) {
		if (fs.existsSync(embedded)) {
			throw new Error("macos_distribution_profile_unexpected: a release without the entitlement embeds a provisioning profile");
		}
		return;
	}
	if (!fs.existsSync(embedded) || !fs.readFileSync(embedded).equals(fs.readFileSync(expected.profilePath))) {
		throw new Error("macos_distribution_profile_drift: Contents/embedded.provisionprofile is not the profile the release checked");
	}
	const keys = Object.keys(claimed);
	for (const file of machOExecutablesUnder(path.join(assets.app, "Contents"))) {
		if (file === assets.executable) continue;
		const leaked = Object.keys(readEntitlements(file)).filter((key) => keys.includes(key));
		if (leaked.length > 0) {
			throw new Error(
				`macos_distribution_entitlement_leak: ${path.relative(assets.app, file)} claims ${leaked.join(", ")}; only the main executable may`,
			);
		}
	}
}
