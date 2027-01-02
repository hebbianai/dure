import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, beforeEach, expect, test } from "vitest";
import {
	APP_LIBRARY_RELATIVE_PATH,
	carriesSessionStarter,
	carriesSharedExecutable,
	macosVersionAtMost,
	readMachoArchs,
	readMachoMinos,
	readMachoSdk,
	readSessionStarterReceipt,
	SESSION_STARTER_ARCHIVE,
	SESSION_STARTER_RECEIPT,
	SESSION_STARTER_RESOURCE_DIR,
	verifySessionStarter,
} from "./macos-session-starter.mjs";

const IDENTITY = "Developer ID Application: Example Team (8L5WFHS4F9)";
const BUILD_UUID = "11111111-2222-3333-4444-5555555555AA";
const COMMIT = "9cb69f688965949756a4392a7c5547e7bbfb5d4f";
const VALID_PLIST = Object.freeze({
	CFBundleIdentifier: "io.hebbian.ade",
	CFBundleExecutable: "Dure",
	CFBundlePackageType: "APPL",
	CFBundleShortVersionString: "0.0.1",
	CFBundleVersion: "0",
	LSUIElement: true,
});

let root;
let app;
let sourceRoot;

function writeMachO(file, extra = "") {
	fs.mkdirSync(path.dirname(file), { recursive: true });
	const header = Buffer.alloc(32);
	header.writeUInt32LE(0xfeedfacf, 0);
	header.writeUInt32LE(2, 12); // MH_EXECUTE
	fs.writeFileSync(file, Buffer.concat([header, Buffer.from(extra)]));
}

function buildStarterTar(outFile, { extraExecutable = false, extraTopLevel = false, symlinkInside = false } = {}) {
	const stage = fs.mkdtempSync(path.join(root, "stage-"));
	writeMachO(path.join(stage, "Dure.app/Contents/MacOS/Dure"), "starter");
	if (extraExecutable) writeMachO(path.join(stage, "Dure.app/Contents/MacOS/extra"), "extra");
	if (symlinkInside) fs.symlinkSync("Info.plist", path.join(stage, "Dure.app/Contents/link"));
	fs.writeFileSync(path.join(stage, "Dure.app/Contents/Info.plist"), "<plist/>");
	const entries = ["Dure.app"];
	if (extraTopLevel) {
		fs.writeFileSync(path.join(stage, "stray.txt"), "stray");
		entries.push("stray.txt");
	}
	execFileSync("tar", ["-cf", outFile, "-C", stage, ...entries]);
	fs.rmSync(stage, { recursive: true, force: true });
}

function seedCommittedAndBundled(options = {}) {
	const sourceDir = path.join(sourceRoot, "src-tauri", SESSION_STARTER_RESOURCE_DIR);
	const bundledDir = path.join(app, "Contents", "Resources", SESSION_STARTER_RESOURCE_DIR);
	fs.rmSync(sourceDir, { recursive: true, force: true });
	fs.rmSync(bundledDir, { recursive: true, force: true });
	fs.mkdirSync(sourceDir, { recursive: true });
	fs.mkdirSync(bundledDir, { recursive: true });
	const sourceArchive = path.join(sourceDir, SESSION_STARTER_ARCHIVE);
	buildStarterTar(sourceArchive, options);
	const sha256 = createHash("sha256").update(fs.readFileSync(sourceArchive)).digest("hex");
	const receipt = { sha256, build: BUILD_UUID, commit: COMMIT };
	const sourceReceipt = path.join(sourceDir, SESSION_STARTER_RECEIPT);
	fs.writeFileSync(sourceReceipt, `${JSON.stringify(receipt, null, "\t")}\n`);
	fs.copyFileSync(sourceArchive, path.join(bundledDir, SESSION_STARTER_ARCHIVE));
	fs.copyFileSync(sourceReceipt, path.join(bundledDir, SESSION_STARTER_RECEIPT));
	return {
		bundledDir,
		sourceArchive,
		sourceReceipt,
		bundledArchive: path.join(bundledDir, SESSION_STARTER_ARCHIVE),
		bundledReceipt: path.join(bundledDir, SESSION_STARTER_RECEIPT),
		receipt,
	};
}

function okCheck(_stage, _command, args) {
	if (args[0] === "--display") {
		return "CodeDirectory v=20500 flags=0x10000(runtime)\nTimestamp=Dec 29, 2026 at 9:35:00 AM\n";
	}
	return "";
}

function verify(overrides = {}) {
	return verifySessionStarter(app, {
		expected: true,
		sourceRoot,
		identity: IDENTITY,
		check: okCheck,
		readEntitlements: () => ({}),
		info: () => ({ ...VALID_PLIST }),
		readUuid: () => BUILD_UUID,
		...overrides,
	});
}

beforeEach(() => {
	root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-session-starter-test-"));
	app = path.join(root, "Dure.app");
	sourceRoot = path.join(root, "source");
	fs.mkdirSync(path.join(app, "Contents", "Resources"), { recursive: true });
	fs.mkdirSync(path.join(sourceRoot, "src-tauri"), { recursive: true });
});

afterEach(() => fs.rmSync(root, { recursive: true, force: true }));

test("accepts an unchanged, signed, notarized, entitlement-free session starter with exact requirement", () => {
	seedCommittedAndBundled();
	const calls = [];
	expect(() =>
		verify({
			check: (stage, command, args) => {
				calls.push({ stage, command, args });
				return okCheck(stage, command, args);
			},
		}),
	).not.toThrow();
	expect(calls.map(({ stage, command }) => `${stage}:${command}`)).toEqual([
		"signature:codesign",
		"resource_signature:codesign",
		"resource_identity:codesign",
		"ticket:xcrun",
		"gatekeeper:spctl",
	]);
	const signatureArgs = calls[0].args;
	expect(signatureArgs).toContain("--deep");
	expect(signatureArgs).toContain("--strict");
	const requirement = signatureArgs[signatureArgs.indexOf("--test-requirement") + 1];
	expect(requirement).toBe(
		'=identifier "io.hebbian.ade" and anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] and certificate leaf[field.1.2.840.113635.100.6.1.13] and certificate leaf[subject.OU] = "8L5WFHS4F9"',
	);
});

test("refuses missing sourceRoot or non-Developer-ID identity", () => {
	seedCommittedAndBundled();
	expect(() => verify({ sourceRoot: "" })).toThrow("macos_session_starter_source_root_required");
	expect(() => verify({ identity: "Apple Development: Example (8L5WFHS4F9)" })).toThrow(
		"macos_distribution_developer_id_required",
	);
});

test("refuses malformed receipt fields", () => {
	const file = path.join(root, "receipt.json");
	expect(() => readSessionStarterReceipt(file)).toThrow("macos_session_starter_receipt_missing");
	const valid = { sha256: "a".repeat(64), build: BUILD_UUID, commit: COMMIT };
	for (const [override, error] of [
		[{ sha256: "not-hex" }, "macos_session_starter_receipt_sha256_invalid"],
		[{ build: BUILD_UUID.toLowerCase() }, "macos_session_starter_receipt_build_invalid"],
		[{ commit: "short" }, "macos_session_starter_receipt_commit_invalid"],
	]) {
		fs.writeFileSync(file, JSON.stringify({ ...valid, ...override }));
		expect(() => readSessionStarterReceipt(file)).toThrow(error);
	}
});

test("refuses a missing bundled archive, receipt, or stray bundled files", () => {
	const { bundledArchive, bundledReceipt, bundledDir } = seedCommittedAndBundled();
	fs.rmSync(bundledArchive);
	expect(() => verify()).toThrow("macos_session_starter_missing");
	seedCommittedAndBundled();
	fs.rmSync(bundledReceipt);
	expect(() => verify()).toThrow("macos_session_starter_receipt_missing");
	seedCommittedAndBundled();
	fs.writeFileSync(path.join(bundledDir, "extra.txt"), "stray");
	expect(() => verify()).toThrow("macos_session_starter_bundle_entries_unexpected");
});

test("refuses a bundled archive or receipt that drifted from the committed files", () => {
	const { bundledArchive, bundledReceipt } = seedCommittedAndBundled();
	fs.appendFileSync(bundledArchive, "drift");
	expect(() => verify()).toThrow("macos_session_starter_drift");
	seedCommittedAndBundled();
	fs.appendFileSync(bundledReceipt, "\n");
	expect(() => verify()).toThrow("macos_session_starter_receipt_drift");
});

test("refuses a source archive whose hash does not match its receipt", () => {
	const { sourceArchive } = seedCommittedAndBundled();
	fs.appendFileSync(sourceArchive, "tampered");
	expect(() => verify()).toThrow("macos_session_starter_source_drift");
});

test("refuses hardened runtime, timestamp, entitlement, plist, UUID, symlink, or layout violations", () => {
	seedCommittedAndBundled();
	expect(() =>
		verify({
			check: (_stage, _command, args) =>
				args[0] === "--display" ? "CodeDirectory v=20500 flags=0x0(none)\nTimestamp=Dec 29, 2026\n" : "",
		}),
	).toThrow("macos_distribution_resource_hardened_runtime_required");
	expect(() =>
		verify({
			check: (_stage, _command, args) =>
				args[0] === "--display" ? "CodeDirectory v=20500 flags=0x10000(runtime)\n" : "",
		}),
	).toThrow("macos_distribution_resource_secure_timestamp_required");
	expect(() => verify({ readEntitlements: () => ({ "com.apple.security.cs.allow-jit": true }) })).toThrow(
		"macos_session_starter_claims_entitlements",
	);
	for (const override of [
		{ CFBundleIdentifier: "io.hebbian.other" },
		{ CFBundleExecutable: "dure" },
		{ CFBundlePackageType: "BNDL" },
		{ CFBundleShortVersionString: "0.3.98" },
		{ CFBundleVersion: "1" },
		{ LSUIElement: false },
	]) {
		expect(() => verify({ info: () => ({ ...VALID_PLIST, ...override }) })).toThrow(
			"macos_session_starter_plist_unexpected",
		);
	}
	expect(() => verify({ readUuid: () => "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE" })).toThrow(
		"macos_session_starter_build_drift",
	);
	seedCommittedAndBundled({ extraExecutable: true });
	expect(() => verify()).toThrow("macos_session_starter_unexpected_executables");
	seedCommittedAndBundled({ extraTopLevel: true });
	expect(() => verify()).toThrow("macos_session_starter_archive_path_unexpected");
	seedCommittedAndBundled({ symlinkInside: true });
	expect(() => verify()).toThrow("macos_session_starter_entry_type_unexpected");
});

test("detects session starter bundling with or without trailing slashes and skips older sources", () => {
	expect(() => verify({ expected: false })).not.toThrow();
	const configFile = path.join(sourceRoot, "src-tauri", "tauri.macos.conf.json");
	fs.writeFileSync(
		configFile,
		JSON.stringify({ bundle: { macOS: { files: { "Resources/resources/dictation": "resources/dictation" } } } }),
	);
	expect(carriesSessionStarter(sourceRoot)).toBe(false);
	fs.writeFileSync(
		configFile,
		JSON.stringify({ bundle: { macOS: { files: { "Resources/resources/session-starter/": "resources/session-starter/" } } } }),
	);
	expect(carriesSessionStarter(sourceRoot)).toBe(true);
	expect(carriesSharedExecutable(sourceRoot)).toBe(false);
	fs.mkdirSync(path.join(sourceRoot, "src-tauri", "src"), { recursive: true });
	fs.writeFileSync(
		path.join(sourceRoot, "src-tauri", "src", "lib.rs"),
		'#[no_mangle]\npub extern "C" fn dure_app_run() { run(); }\n',
	);
	// PR 1 shape (dure_app_run present, old starter without src-tauri/Info.plist): stays monolithic.
	expect(carriesSharedExecutable(sourceRoot)).toBe(false);
	fs.writeFileSync(
		path.join(sourceRoot, "src-tauri", "Info.plist"),
		"<plist version=\"1.0\"><dict><key>NSLocalNetworkUsageDescription</key><string>Local network</string></dict></plist>",
	);
	expect(carriesSharedExecutable(sourceRoot)).toBe(true);
	seedCommittedAndBundled();
	expect(() => verify({ sharedExecutable: true })).toThrow("macos_shared_executable_library_missing");
});

test("this repository commits a valid pre-signed session starter and receipt", () => {
	const repoRoot = path.resolve(import.meta.dirname, "../..");
	expect(carriesSessionStarter(repoRoot)).toBe(true);
	const starterDir = path.join(repoRoot, "src-tauri", SESSION_STARTER_RESOURCE_DIR);
	expect(fs.readdirSync(starterDir).sort()).toEqual([SESSION_STARTER_RECEIPT, SESSION_STARTER_ARCHIVE]);
	const archive = path.join(starterDir, SESSION_STARTER_ARCHIVE);
	const receipt = readSessionStarterReceipt(path.join(starterDir, SESSION_STARTER_RECEIPT));
	const actualSha = createHash("sha256").update(fs.readFileSync(archive)).digest("hex");
	expect(actualSha).toBe(receipt.sha256);
	const entries = execFileSync("tar", ["-tf", archive], { encoding: "utf8" })
		.split(/\r?\n/)
		.filter((entry) => entry.length > 0);
	expect(entries.every((entry) => entry === "Dure.app/" || entry.startsWith("Dure.app/"))).toBe(true);
	expect(entries).toContain("Dure.app/Contents/MacOS/Dure");
	expect(entries).toContain("Dure.app/Contents/Info.plist");
	expect(entries).toContain("Dure.app/Contents/Resources/icon.icns");
	expect(entries).toContain("Dure.app/Contents/_CodeSignature/CodeResources");
	expect(entries).toContain("Dure.app/Contents/CodeResources");
});

test("parses Mach-O minos and architectures and compares macOS versions numerically", () => {
	expect(macosVersionAtMost("11.0", "11.0")).toBe(true);
	expect(macosVersionAtMost("10.15", "11.0")).toBe(true);
	expect(macosVersionAtMost("11.0", "15.0")).toBe(true);
	expect(macosVersionAtMost("11.0.1", "11.0")).toBe(false);
	expect(macosVersionAtMost("15.0", "11.0")).toBe(false);
	expect(macosVersionAtMost("bad", "11.0")).toBe(false);

	expect(
		readMachoMinos("/tmp/bin", () => "cmd LC_BUILD_VERSION\n  platform 1\n  minos 11.0\n  sdk 15.2\n"),
	).toBe("11.0");
	expect(
		readMachoMinos(
			"/tmp/bin",
			() => "cmd LC_BUILD_VERSION\n  minos 11.0\ncmd LC_BUILD_VERSION\n  minos 14.2\n",
		),
	).toBe("14.2");
	expect(
		readMachoMinos("/tmp/bin", () => "cmd LC_VERSION_MIN_MACOSX\n  version 10.15\n  sdk 11.0\n"),
	).toBe("10.15");
	expect(() => readMachoMinos("/tmp/bin", () => "no version here")).toThrow("macos_session_starter_minos_unreadable");

	expect(
		readMachoSdk("/tmp/bin", () => "cmd LC_BUILD_VERSION\n  minos 11.0\n  sdk 15.5\n"),
	).toBe("15.5");
	expect(
		readMachoSdk("/tmp/bin", () => "cmd LC_BUILD_VERSION\n  sdk 15.2\ncmd LC_BUILD_VERSION\n  sdk 15.5\n"),
	).toBe("15.5");
	expect(() => readMachoSdk("/tmp/bin", () => "no sdk here")).toThrow("macos_session_starter_sdk_unreadable");

	expect(readMachoArchs("/tmp/bin", () => "x86_64 arm64\n")).toEqual(["arm64", "x86_64"]);
	expect(() => readMachoArchs("/tmp/bin", () => "   \n")).toThrow("macos_session_starter_archs_unreadable");
});

test("verifies shared-executable UUID, minos, archs, dylib entitlements, and library validation when libdure_app.dylib is present", () => {
	seedCommittedAndBundled();
	const writeDylib = (file) => {
		fs.mkdirSync(path.dirname(file), { recursive: true });
		const header = Buffer.alloc(32);
		header.writeUInt32LE(0xfeedfacf, 0);
		header.writeUInt32LE(6, 12); // MH_DYLIB
		fs.writeFileSync(file, header);
	};
	writeMachO(path.join(app, "Contents/MacOS/dure"), "shared");
	writeDylib(path.join(app, APP_LIBRARY_RELATIVE_PATH));

	const sharedInfo = (target) =>
		target === app
			? {
					CFBundleExecutable: "dure",
					LSMinimumSystemVersion: "11.0",
					NSLocalNetworkUsageDescription: "Lets agents and terminals in Dure reach other devices on your local network.",
				}
			: { ...VALID_PLIST, LSMinimumSystemVersion: "11.0" };
	const sharedVerify = (overrides = {}) =>
		verify({
			info: sharedInfo,
			readMinos: () => "11.0",
			readArchs: () => ["arm64"],
			...overrides,
		});

	expect(() => sharedVerify()).not.toThrow();

	// Missing NSLocalNetworkUsageDescription on Dure.app is refused.
	expect(() =>
		sharedVerify({
			info: (target) =>
				target === app
					? { CFBundleExecutable: "dure", LSMinimumSystemVersion: "11.0" }
					: { ...VALID_PLIST, LSMinimumSystemVersion: "11.0" },
		}),
	).toThrow("macos_shared_executable_app_usage_description_missing");

	// Main executable UUID mismatch.
	expect(() =>
		sharedVerify({
			readUuid: (file) => (file.endsWith("/dure") ? "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE" : BUILD_UUID),
		}),
	).toThrow("macos_shared_executable_uuid_mismatch");

	// Starter minos newer than app's LSMinimumSystemVersion.
	expect(() => sharedVerify({ readMinos: () => "15.0" })).toThrow("macos_shared_executable_minos_too_new");

	// Bundled app library minos newer than app's LSMinimumSystemVersion.
	expect(() =>
		sharedVerify({ readMinos: (file) => (file.endsWith("libdure_app.dylib") ? "15.0" : "11.0") }),
	).toThrow("macos_shared_executable_library_minos_too_new");

	// Starter plist LSMinimumSystemVersion newer than app's.
	expect(() =>
		sharedVerify({
			info: (target) =>
				target === app
					? {
							CFBundleExecutable: "dure",
							LSMinimumSystemVersion: "11.0",
							NSLocalNetworkUsageDescription: "Local network",
						}
					: { ...VALID_PLIST, LSMinimumSystemVersion: "15.0" },
		}),
	).toThrow("macos_shared_executable_plist_minos_too_new");

	// Architecture mismatch between starter and app executable, or between app library and app executable.
	expect(() =>
		sharedVerify({ readArchs: (file) => (file.endsWith("/dure") ? ["arm64", "x86_64"] : ["arm64"]) }),
	).toThrow("macos_shared_executable_archs_mismatch");
	expect(() =>
		sharedVerify({ readArchs: (file) => (file.endsWith("libdure_app.dylib") ? ["x86_64"] : ["arm64"]) }),
	).toThrow("macos_shared_executable_library_archs_mismatch");

	// Bundled app library claims entitlements.
	expect(() =>
		sharedVerify({
			readEntitlements: (file) =>
				file.endsWith("libdure_app.dylib") ? { "com.apple.security.cs.allow-jit": true } : {},
		}),
	).toThrow("macos_shared_executable_library_claims_entitlements");

	// Main executable disables library validation.
	expect(() =>
		sharedVerify({
			readEntitlements: (file) =>
				file.endsWith("/dure") ? { "com.apple.security.cs.disable-library-validation": true } : {},
		}),
	).toThrow("macos_distribution_library_validation_disabled");

	// Bundled app library is a dangling symlink or non-dylib.
	const libPath = path.join(app, APP_LIBRARY_RELATIVE_PATH);
	fs.rmSync(libPath);
	fs.symlinkSync("/nonexistent/libdure_app.dylib", libPath);
	expect(() => sharedVerify()).toThrow("macos_shared_executable_library_invalid");
	fs.rmSync(libPath);
	fs.writeFileSync(libPath, "not a dylib");
	expect(() => sharedVerify()).toThrow("macos_shared_executable_library_invalid");

	// Symlinked Contents/Frameworks directory is refused.
	const outsideFw = path.join(root, "outside-fw");
	fs.mkdirSync(outsideFw);
	writeDylib(path.join(outsideFw, "libdure_app.dylib"));
	fs.rmSync(path.join(app, "Contents/Frameworks"), { recursive: true });
	fs.symlinkSync(outsideFw, path.join(app, "Contents/Frameworks"));
	expect(() => sharedVerify()).toThrow("macos_shared_executable_library_invalid");
});
