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
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { signedEntitlements } from "./lib/macos-distribution-verification.mjs";
import { verifyMacosExecutables } from "./lib/macos-executable-signing.mjs";
import {
	macosVersionAtMost,
	readAppMinimumSystemVersion,
	readMachoArchs,
	readMachoMinos,
	readMachoSdk,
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
	const resources = path.join(contents, "Resources");
	fs.mkdirSync(resources);
	icon(path.join(resources, "icon.icns"));
	const bundledResources = path.join(source, "bundle/Resources");
	if (fs.existsSync(bundledResources)) {
		for (const entry of fs.readdirSync(bundledResources).sort()) {
			if (!entry.endsWith(".lproj")) continue;
			const srcStrings = path.join(bundledResources, entry, "InfoPlist.strings");
			if (!fs.lstatSync(srcStrings).isFile()) continue;
			const destDir = path.join(resources, entry);
			fs.mkdirSync(destDir, { recursive: true });
			const destStrings = path.join(destDir, "InfoPlist.strings");
			fs.copyFileSync(srcStrings, destStrings);
			run("plutil", ["-lint", destStrings]);
		}
	}
}

/** Proves the signed executable's app role under Hardened Runtime with the real
 * Developer ID certificate: a stand-in `Dure.app` (normal release version, no
 * `LSUIElement`, hardened, zero entitlements) runs a same-identity library and
 * refuses an ad-hoc library via kernel Library Validation. */
function verifyAppRole(program, identity) {
	const temp = fs.mkdtempSync(path.join(process.env.RUNNER_TEMP || os.tmpdir(), "dure-starter-app-role-"));
	try {
		const app = path.join(temp, "Dure.app");
		const macos = path.join(app, "Contents", "MacOS");
		const frameworks = path.join(app, "Contents", "Frameworks");
		fs.mkdirSync(macos, { recursive: true });
		fs.mkdirSync(frameworks, { recursive: true });
		const exe = path.join(macos, "dure");
		fs.copyFileSync(program, exe);
		fs.chmodSync(exe, 0o755);
		fs.writeFileSync(
			path.join(app, "Contents", "Info.plist"),
			`<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleExecutable</key><string>dure</string>
	<key>CFBundleIdentifier</key><string>io.hebbian.ade</string>
	<key>CFBundleName</key><string>Dure</string>
	<key>CFBundlePackageType</key><string>APPL</string>
	<key>CFBundleShortVersionString</key><string>0.1.0</string>
	<key>CFBundleVersion</key><string>1</string>
	<key>LSMinimumSystemVersion</key><string>${minSystemVersion}</string>
</dict>
</plist>
`,
		);
		const stubSource = path.join(temp, "stub_app.c");
		fs.writeFileSync(
			stubSource,
			`#include <stdio.h>
#include <stdlib.h>
void dure_app_run(void) {
  const char *p = getenv("DURE_SIGN_VERIFY_MARKER");
  if (!p) exit(91);
  FILE *f = fopen(p, "wb");
  if (!f) exit(92);
  fputs("ok", f);
  fclose(f);
}
`,
		);
		const dylib = path.join(frameworks, "libdure_app.dylib");
		run("/usr/bin/clang", [
			"-arch",
			"arm64",
			"-dynamiclib",
			`-mmacosx-version-min=${minSystemVersion}`,
			"-install_name",
			"@executable_path/../Frameworks/libdure_app.dylib",
			"-o",
			dylib,
			stubSource,
		]);

		// Pass `runtime,library` (CS_REQUIRE_LV) on the stand-in app so kernel
		// Library Validation is active even when SIP is disabled (as on
		// GitHub-hosted macOS 15 runners, where `--options runtime` alone leaves
		// CS_FORCED_LV unset).
		// 1. Same Developer ID identity, hardened runtime + Library Validation,
		// zero entitlements: must load and run.
		run("codesign", ["--force", "--sign", identity, "--options", "runtime", "--timestamp", dylib]);
		run("codesign", ["--force", "--sign", identity, "--options", "runtime,library", "--timestamp", app]);
		run("codesign", ["--verify", "--deep", "--strict", app]);
		const okMarker = path.join(temp, "ok.txt");
		const okRun = spawnSync(exe, [], {
			env: { ...env, DURE_SIGN_VERIFY_MARKER: okMarker },
			encoding: "utf8",
			timeout: 15_000,
		});
		if (okRun.status !== 0 || !fs.existsSync(okMarker) || fs.readFileSync(okMarker, "utf8") !== "ok") {
			throw new Error(
				`session_starter_app_role_same_identity_failed: status ${okRun.status}, signal ${okRun.signal}, stderr ${JSON.stringify(okRun.stderr)}`,
			);
		}

		// 2. Ad-hoc library inside the same Developer ID hardened app: must be refused by Library Validation.
		run("codesign", ["--force", "--sign", "-", dylib]);
		run("codesign", ["--force", "--sign", identity, "--options", "runtime,library", "--timestamp", app]);
		const dylibInfo = spawnSync("codesign", ["--display", "--verbose=2", dylib], { encoding: "utf8" });
		if (!/Signature=adhoc/i.test(`${dylibInfo.stdout}\n${dylibInfo.stderr}`)) {
			throw new Error("session_starter_app_role_adhoc_setup_failed: stub library is not ad-hoc signed");
		}
		const refusedMarker = path.join(temp, "refused.txt");
		// Starter-prefix arg avoids blocking on the interactive damaged-app alert
		// while still taking the app-loader path (stand-in Info.plist fails starter check).
		const refusedRun = spawnSync(exe, ["io.hebbian.ade.session-starter.app-role-check"], {
			env: { ...env, DURE_SIGN_VERIFY_MARKER: refusedMarker },
			encoding: "utf8",
			timeout: 15_000,
		});
		if (
			refusedRun.status !== 1 ||
			fs.existsSync(refusedMarker) ||
			!refusedRun.stderr.includes("could not load bundled app library")
		) {
			throw new Error(
				`session_starter_app_role_adhoc_not_refused: status ${refusedRun.status}, signal ${refusedRun.signal}, marker ${fs.existsSync(refusedMarker)}, stderr ${JSON.stringify(refusedRun.stderr)}`,
			);
		}
	} finally {
		fs.rmSync(temp, { recursive: true, force: true });
	}
}

/** Proves the starter claims no entitlements, meets minos/arch bounds, enters
 * starter mode (status 1 with empty stderr when no service answers — the app
 * loader path writes `dure: ...` to stderr), and proves the app role under
 * Hardened Runtime with the real certificate. */
function verify(app, identity) {
	const program = path.join(app, "Contents/MacOS/Dure");
	verifyMacosExecutables([program], (stage, command, args) => {
		const result = spawnSync(command, args, { encoding: "utf8" });
		if (result.status !== 0) throw new Error(`session_starter_${stage}_failed: ${result.stderr}`);
		return `${result.stdout}\n${result.stderr}`;
	});
	if (Object.keys(signedEntitlements(program)).length > 0) throw new Error("session_starter_claims_entitlements");
	const minos = readMachoMinos(program);
	const sdk = readMachoSdk(program);
	if (!macosVersionAtMost(minos, minSystemVersion)) {
		throw new Error(`session_starter_minos_too_new: built minos ${minos} exceeds app minimum ${minSystemVersion}`);
	}
	const archs = readMachoArchs(program);
	if (archs.join(",") !== EXPECTED_ARCHS.join(",")) {
		throw new Error(`session_starter_archs_unexpected: got [${archs.join(",")}], expected [${EXPECTED_ARCHS.join(",")}]`);
	}
	const starterRun = spawnSync(program, ["io.hebbian.ade.session-starter.none"], {
		env,
		encoding: "utf8",
		timeout: 15_000,
	});
	if (starterRun.status !== 1 || starterRun.stderr !== "") {
		throw new Error(
			`session_starter_does_not_run: status ${starterRun.status}, signal ${starterRun.signal}, stderr ${JSON.stringify(starterRun.stderr)}`,
		);
	}
	verifyAppRole(program, identity);
	console.log(
		`Verified starter role and app role (same-identity library ran, ad-hoc library refused); minos ${minos}, sdk ${sdk}, archs ${archs.join(",")}.`,
	);
	return { minos, sdk, archs };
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
	const { minos, sdk } = verify(app, identity);
	const archive = path.join(output, "session-starter.tar");
	run("tar", ["--no-xattrs", "--no-mac-metadata", "-cf", archive, "-C", output, "Dure.app"]);
	const uuid = /^UUID: ([\dA-F-]{36})/m.exec(run("dwarfdump", ["--uuid", path.join(app, "Contents/MacOS/Dure")]))?.[1];
	const receipt = {
		sha256: createHash("sha256").update(fs.readFileSync(archive)).digest("hex"),
		build: uuid,
		commit: run("git", ["rev-parse", "HEAD"]).trim(),
	};
	fs.writeFileSync(path.join(output, "session-starter.json"), `${JSON.stringify(receipt, null, "\t")}\n`);
	console.log(`Signed session starter ${receipt.build} (minos ${minos}, sdk ${sdk}, ${receipt.sha256}).`);
}

try {
	main(process.argv[2]);
} catch (error) {
	console.error(error instanceof Error ? error.message : String(error));
	process.exitCode = 1;
}
