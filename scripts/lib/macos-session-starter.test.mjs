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

const IDENTITY = "Developer ID Application: Hebbian AI Inc. (8L5WFHS4F9)";
const BUILD_UUID = "11111111-2222-3333-4444-555555555555";
const COMMIT = "9cb69f688965949756a4392a7c5547e7bbfb5d4f";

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

function buildStarterTar(outFile, { extraExecutable = false, extraTopLevel = false } = {}) {
	const stage = fs.mkdtempSync(path.join(root, "stage-"));
	writeMachO(path.join(stage, "Dure.app/Contents/MacOS/Dure"), "starter");
	if (extraExecutable) writeMachO(path.join(stage, "Dure.app/Contents/MacOS/extra"), "extra");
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
	return { sourceArchive, sourceReceipt, bundledArchive: path.join(bundledDir, SESSION_STARTER_ARCHIVE), bundledReceipt: path.join(bundledDir, SESSION_STARTER_RECEIPT), receipt };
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
		info: () => ({ CFBundleIdentifier: "io.hebbian.ade", CFBundleExecutable: "Dure", LSUIElement: true }),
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

test("accepts an unchanged, signed, notarized, entitlement-free session starter", () => {
	seedCommittedAndBundled();
	const stages = [];
	expect(() =>
		verify({
			check: (stage, command, args) => {
				stages.push(`${stage}:${command}`);
				return okCheck(stage, command, args);
			},
		}),
	).not.toThrow();
	expect(stages).toEqual([
		"signature:codesign",
		"resource_signature:codesign",
		"resource_identity:codesign",
		"ticket:xcrun",
		"gatekeeper:spctl",
	]);
});

test("refuses a missing bundled archive or receipt", () => {
	const { bundledArchive, bundledReceipt } = seedCommittedAndBundled();
	fs.rmSync(bundledArchive);
	expect(() => verify()).toThrow("macos_session_starter_missing");
	seedCommittedAndBundled();
	fs.rmSync(bundledReceipt);
	expect(() => verify()).toThrow("macos_session_starter_receipt_missing");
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

test("refuses a starter that claims any entitlement, has wrong plist metadata, wrong UUID, or extra binaries", () => {
	seedCommittedAndBundled();
	expect(() => verify({ readEntitlements: () => ({ "com.apple.security.cs.allow-jit": true }) })).toThrow(
		"macos_session_starter_claims_entitlements",
	);
	expect(() => verify({ info: () => ({ CFBundleIdentifier: "io.hebbian.other", CFBundleExecutable: "Dure", LSUIElement: true }) })).toThrow(
		"macos_session_starter_plist_unexpected",
	);
	expect(() => verify({ readUuid: () => "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE" })).toThrow(
		"macos_session_starter_build_drift",
	);
	seedCommittedAndBundled({ extraExecutable: true });
	expect(() => verify()).toThrow("macos_session_starter_unexpected_executables");
	seedCommittedAndBundled({ extraTopLevel: true });
	expect(() => verify()).toThrow("macos_session_starter_layout_unexpected");
});

test("skips when the source is older than the session starter", () => {
	expect(() => verify({ expected: false })).not.toThrow();
	fs.writeFileSync(
		path.join(sourceRoot, "src-tauri", "tauri.macos.conf.json"),
		JSON.stringify({ bundle: { macOS: { files: { "Resources/resources/dictation": "resources/dictation" } } } }),
	);
	expect(carriesSessionStarter(sourceRoot)).toBe(false);
});

test("this repository commits a valid pre-signed session starter and receipt", () => {
	const repoRoot = path.resolve(import.meta.dirname, "../..");
	expect(carriesSessionStarter(repoRoot)).toBe(true);
	const starterDir = path.join(repoRoot, "src-tauri", SESSION_STARTER_RESOURCE_DIR);
	const archive = path.join(starterDir, SESSION_STARTER_ARCHIVE);
	const receipt = readSessionStarterReceipt(path.join(starterDir, SESSION_STARTER_RECEIPT));
	const actualSha = createHash("sha256").update(fs.readFileSync(archive)).digest("hex");
	expect(actualSha).toBe(receipt.sha256);
	const entries = execFileSync("tar", ["-tf", archive], { encoding: "utf8" }).split("\n");
	expect(entries).toContain("Dure.app/Contents/MacOS/Dure");
	expect(entries).toContain("Dure.app/Contents/Info.plist");
	expect(entries).toContain("Dure.app/Contents/Resources/icon.icns");
	expect(entries).toContain("Dure.app/Contents/_CodeSignature/CodeResources");
	expect(entries).toContain("Dure.app/Contents/CodeResources");
});
