#!/usr/bin/env node
// Builds, signs and notarizes the session starter (#4060) once, for every
// release: macOS asks the person again for each new build of it. The workflow
// session-starter.yml runs this. A release never does.
//
//   sign-session-starter.mjs <output folder>
//
// It leaves the signed app as session-starter.tar, and session-starter.json,
// which says what the file is and which commit it was built from.
// Environment: APPLE_SIGNING_IDENTITY and one notarization route.
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { signedEntitlements } from "./lib/macos-distribution-verification.mjs";
import { verifyMacosExecutables } from "./lib/macos-executable-signing.mjs";
import {
	macosVersionAtMost,
	readAppMinimumSystemVersion,
	readMachoArchs,
	readMachoMinos,
} from "./lib/macos-session-starter.mjs";
import { notarizeAndStaple, withoutNotarization } from "./lib/macos-notarization.mjs";
import { developerIdTeam } from "./lib/macos-signing-readiness.mjs";

const TARGET = "aarch64-apple-darwin";
const EXPECTED_ARCHS = ["arm64"];
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const source = path.join(root, "hmux/crates/hmux-session-starter");
const env = withoutNotarization(process.env);
const minSystemVersion = readAppMinimumSystemVersion(root);

function run(command, args, options = {}) {
	return execFileSync(command, args, { cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"], env, ...options });
}

function build() {
	run("cargo", ["build", "--release", "--locked", "--manifest-path", "hmux/Cargo.toml", "-p", "hmux-session-starter", "--target", TARGET], {
		stdio: "inherit",
		env: { ...env, MACOSX_DEPLOYMENT_TARGET: minSystemVersion, CARGO_PROFILE_RELEASE_STRIP: "symbols" },
	});
	return path.join(process.env.CARGO_TARGET_DIR || path.join(root, "hmux/target"), TARGET, "release/hmux-session-starter");
}

/** Dure's icon without the pictures above 256 pixels, most of its 0.9 MB: a
 * list shows it small. */
function icon(target) {
	const pictures = `${target}.iconset`;
	run("iconutil", ["--convert", "iconset", "--output", pictures, "src-tauri/icons/icon.icns"]);
	for (const name of ["icon_256x256@2x", "icon_512x512", "icon_512x512@2x"]) fs.rmSync(path.join(pictures, `${name}.png`));
	run("iconutil", ["--convert", "icns", "--output", target, pictures]);
	fs.rmSync(pictures, { recursive: true });
}

function assemble(program, app) {
	const contents = path.join(app, "Contents");
	fs.mkdirSync(path.join(contents, "MacOS"), { recursive: true });
	fs.copyFileSync(program, path.join(contents, "MacOS/Dure"));
	fs.copyFileSync(path.join(source, "bundle/Info.plist"), path.join(contents, "Info.plist"));
	fs.mkdirSync(path.join(contents, "Resources"));
	icon(path.join(contents, "Resources/icon.icns"));
}

/** It claims nothing, and it starts: run with no launchd job behind it and no
 * service to reach, it ends with status 1. One the system stops at launch ends
 * by a signal. */
function verify(app) {
	const program = path.join(app, "Contents/MacOS/Dure");
	verifyMacosExecutables([program], (stage, command, args) => {
		const result = spawnSync(command, args, { encoding: "utf8" });
		if (result.status !== 0) throw new Error(`session_starter_${stage}_failed: ${result.stderr}`);
		return `${result.stdout}\n${result.stderr}`;
	});
	if (Object.keys(signedEntitlements(program)).length > 0) throw new Error("session_starter_claims_entitlements");
	const minos = readMachoMinos(program);
	if (!macosVersionAtMost(minos, minSystemVersion)) {
		throw new Error(`session_starter_minos_too_new: built minos ${minos} exceeds app minimum ${minSystemVersion}`);
	}
	const archs = readMachoArchs(program);
	if (archs.join(",") !== EXPECTED_ARCHS.join(",")) {
		throw new Error(`session_starter_archs_unexpected: got [${archs.join(",")}], expected [${EXPECTED_ARCHS.join(",")}]`);
	}
	const { status, signal } = spawnSync(program, ["io.hebbian.ade.session-starter.none"], { env });
	if (status !== 1) throw new Error(`session_starter_does_not_run: status ${status}, signal ${signal}`);
}

function main(output) {
	const identity = process.env.APPLE_SIGNING_IDENTITY;
	if (!output) throw new Error("usage: sign-session-starter.mjs <output folder>");
	if (!developerIdTeam(identity)) throw new Error("macos_distribution_developer_id_required");
	fs.mkdirSync(output, { recursive: true });
	const app = path.join(output, "Dure.app");
	assemble(build(), app);
	run("codesign", ["--sign", identity, "--options", "runtime", "--timestamp", app]);
	notarizeAndStaple(app);
	verify(app);
	const archive = path.join(output, "session-starter.tar");
	run("tar", ["--no-xattrs", "--no-mac-metadata", "-cf", archive, "-C", output, "Dure.app"]);
	const uuid = /^UUID: ([\dA-F-]{36})/m.exec(run("dwarfdump", ["--uuid", path.join(app, "Contents/MacOS/Dure")]))?.[1];
	const receipt = {
		sha256: createHash("sha256").update(fs.readFileSync(archive)).digest("hex"),
		build: uuid,
		commit: run("git", ["rev-parse", "HEAD"]).trim(),
	};
	fs.writeFileSync(path.join(output, "session-starter.json"), `${JSON.stringify(receipt, null, "\t")}\n`);
	console.log(`Signed session starter ${receipt.build} (${receipt.sha256}).`);
}

try {
	main(process.argv[2]);
} catch (error) {
	console.error(error instanceof Error ? error.message : String(error));
	process.exitCode = 1;
}
