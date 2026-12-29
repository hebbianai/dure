import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, beforeEach, expect, test } from "vitest";
import {
	carriesSessionStarter,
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
