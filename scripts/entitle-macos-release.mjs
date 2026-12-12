#!/usr/bin/env node
// Gives the release app's main executable, and nothing else in the bundle,
// the keychain entitlement (#1441), after Tauri signed everything without it.
// Tauri signs every target with one entitlements file, and the Hmux sidecars
// it would reach are copied out of the bundle, where no profile vouches for
// them, so the system would stop them at launch.
//
//   entitle-macos-release.mjs <Dure.app> <checked profile> <entitlements>
//
// It embeds the profile check-macos-provisioning.mjs accepted, signs the
// outer bundle again with the entitlements, notarizes and staples, then packs
// and signs the updater archive of that final app, replacing Tauri's.
// Environment: APPLE_SIGNING_IDENTITY, one notarization route, and the
// updater key (TAURI_SIGNING_PRIVATE_KEY[_PASSWORD]).
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { verifyReleaseEntitlements } from "./lib/macos-distribution-verification.mjs";
import { notarizeAndStaple } from "./lib/macos-notarization.mjs";
import { readEntitlements } from "./lib/macos-provisioning.mjs";
import { developerIdTeam } from "./lib/macos-signing-readiness.mjs";
import { packUpdaterArchive, signedVersion } from "./lib/macos-updater-archive.mjs";

function codesign(args) {
	execFileSync("codesign", args, { stdio: ["ignore", "inherit", "inherit"] });
}

function main([app, profilePath, entitlementsPath]) {
	if (!app?.endsWith(".app") || !profilePath || !entitlementsPath) {
		throw new Error("usage: entitle-macos-release.mjs <Dure.app> <checked profile> <entitlements>");
	}
	const identity = process.env.APPLE_SIGNING_IDENTITY;
	if (!developerIdTeam(identity)) throw new Error("macos_distribution_developer_id_required");
	// The version Tauri bound into its updater signature, bound again below.
	const version = signedVersion(fs.readFileSync(`${app}.tar.gz.sig`, "utf8"));
	const executable = path.join(
		app,
		"Contents",
		"MacOS",
		execFileSync("plutil", ["-extract", "CFBundleExecutable", "raw", "-o", "-", path.join(app, "Contents", "Info.plist")], {
			encoding: "utf8",
		}).trim(),
	);

	fs.copyFileSync(profilePath, path.join(app, "Contents", "embedded.provisionprofile"));
	// Only the outer bundle: its main executable and seal. Nested code keeps
	// the signatures Tauri gave it, without entitlements.
	codesign(["--force", "--sign", identity, "--options", "runtime", "--timestamp", "--entitlements", entitlementsPath, app]);
	codesign(["--verify", "--deep", "--strict", app]);
	verifyReleaseEntitlements({ app, executable }, { entitlements: readEntitlements(entitlementsPath), profilePath });

	notarizeAndStaple(app);
	const { archive } = packUpdaterArchive(app, version, { cwd: process.cwd() });
	console.log(`Entitled, notarized and packed ${path.basename(app)} ${version} as ${path.basename(archive)}.`);
}

try {
	main(process.argv.slice(2));
} catch (error) {
	console.error(error instanceof Error ? error.message : String(error));
	process.exitCode = 1;
}
