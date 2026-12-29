// The signed macOS session starter (#4060): kept once in the repository as
// `src-tauri/resources/session-starter/session-starter.tar` with its receipt
// `session-starter.json`, carried unchanged into every macOS release, and
// checked before a release can ship.
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { signedEntitlements } from "./macos-distribution-verification.mjs";
import { machOExecutablesUnder, verifyMacosExecutables } from "./macos-executable-signing.mjs";
import { developerIdTeam } from "./macos-signing-readiness.mjs";

export const SESSION_STARTER_RESOURCE_DIR = "resources/session-starter";
export const SESSION_STARTER_ARCHIVE = "session-starter.tar";
export const SESSION_STARTER_RECEIPT = "session-starter.json";

const STARTER_APP = "Dure.app";
const STARTER_PROGRAM = "Dure";
const STARTER_IDENTIFIER = "io.hebbian.ade";
const SHA256_RE = /^[0-9a-f]{64}$/;
const COMMIT_RE = /^[0-9a-f]{40}$/;
const UUID_RE = /^[\dA-F]{8}-[\dA-F]{4}-[\dA-F]{4}-[\dA-F]{4}-[\dA-F]{12}$/;

function systemCheck(stage, command, args) {
	const result = spawnSync(command, args, { encoding: "utf8" });
	if (result.error || result.status !== 0) {
		throw new Error(
			`macos_session_starter_${stage}_failed: ${result.error?.message ?? result.stderr ?? result.stdout}`,
		);
	}
	return `${result.stdout}\n${result.stderr}`;
}

function readInfo(app) {
	const file = path.join(app, "Contents", "Info.plist");
	return JSON.parse(execFileSync("plutil", ["-convert", "json", "-o", "-", file], { encoding: "utf8" }));
}

function readBuildUuid(program) {
	const out = execFileSync("dwarfdump", ["--uuid", program], { encoding: "utf8" });
	const matches = [...out.matchAll(/^UUID: ([\dA-F-]{36})\b/gm)];
	if (matches.length !== 1) throw new Error(`macos_session_starter_uuid_unreadable: ${program}`);
	return matches[0][1];
}

function unpackArchive(archive, destination) {
	execFileSync("tar", ["-xf", archive, "-C", destination], { stdio: ["ignore", "pipe", "pipe"] });
}

function sha256Hex(bytes) {
	return createHash("sha256").update(bytes).digest("hex");
}

/** Whether the source in `root` bundles the pre-signed session starter. A
 * release's checks come from main, and its source can be older than this file. */
export function carriesSessionStarter(root) {
	const configPath = path.join(root, "src-tauri", "tauri.macos.conf.json");
	if (!fs.existsSync(configPath)) return false;
	const config = JSON.parse(fs.readFileSync(configPath, "utf8"));
	const files = config?.bundle?.macOS?.files ?? {};
	return Object.values(files).includes(SESSION_STARTER_RESOURCE_DIR);
}

/** Reads and validates `session-starter.json`. */
export function readSessionStarterReceipt(file) {
	if (!fs.existsSync(file)) throw new Error(`macos_session_starter_receipt_missing: ${file}`);
	const receipt = JSON.parse(fs.readFileSync(file, "utf8"));
	if (!receipt || typeof receipt !== "object") {
		throw new Error(`macos_session_starter_receipt_invalid: ${file}`);
	}
	if (typeof receipt.sha256 !== "string" || !SHA256_RE.test(receipt.sha256)) {
		throw new Error(`macos_session_starter_receipt_sha256_invalid: ${receipt.sha256}`);
	}
	if (typeof receipt.build !== "string" || !UUID_RE.test(receipt.build)) {
		throw new Error(`macos_session_starter_receipt_build_invalid: ${receipt.build}`);
	}
	if (typeof receipt.commit !== "string" || !COMMIT_RE.test(receipt.commit)) {
		throw new Error(`macos_session_starter_receipt_commit_invalid: ${receipt.commit}`);
	}
	return receipt;
}

/** Verifies that `app` carries the exact pre-signed session starter committed
 * in `sourceRoot`, signed by `identity`'s Developer ID team with hardened
 * runtime, stapled notarization ticket, matching build UUID, and no entitlements. */
export function verifySessionStarter(
	app,
	{
		expected = true,
		sourceRoot,
		identity,
		check = systemCheck,
		readEntitlements = signedEntitlements,
		info = readInfo,
		readUuid = readBuildUuid,
		unpack = unpackArchive,
	} = {},
) {
	if (!expected) return;
	if (!sourceRoot) throw new Error("macos_session_starter_source_root_required");
	const team = developerIdTeam(identity);
	if (!team) throw new Error("macos_distribution_developer_id_required");

	const sourceDir = path.join(sourceRoot, "src-tauri", SESSION_STARTER_RESOURCE_DIR);
	const sourceArchive = path.join(sourceDir, SESSION_STARTER_ARCHIVE);
	const sourceReceipt = path.join(sourceDir, SESSION_STARTER_RECEIPT);
	const receipt = readSessionStarterReceipt(sourceReceipt);
	if (!fs.existsSync(sourceArchive)) {
		throw new Error(`macos_session_starter_source_missing: ${sourceArchive}`);
	}
	const sourceBytes = fs.readFileSync(sourceArchive);
	const sourceSha = sha256Hex(sourceBytes);
	if (sourceSha !== receipt.sha256) {
		throw new Error(`macos_session_starter_source_drift: expected ${receipt.sha256}, got ${sourceSha}`);
	}

	const bundledDir = path.join(app, "Contents", "Resources", SESSION_STARTER_RESOURCE_DIR);
	const bundledArchive = path.join(bundledDir, SESSION_STARTER_ARCHIVE);
	const bundledReceipt = path.join(bundledDir, SESSION_STARTER_RECEIPT);
	if (!fs.existsSync(bundledArchive)) {
		throw new Error("macos_session_starter_missing: the app carries no session-starter.tar");
	}
	if (!fs.existsSync(bundledReceipt)) {
		throw new Error("macos_session_starter_receipt_missing: the app carries no session-starter.json");
	}
	const bundledBytes = fs.readFileSync(bundledArchive);
	if (!bundledBytes.equals(sourceBytes)) {
		throw new Error(
			`macos_session_starter_drift: bundled archive (${sha256Hex(bundledBytes)}) differs from committed ${receipt.sha256}`,
		);
	}
	if (!fs.readFileSync(bundledReceipt).equals(fs.readFileSync(sourceReceipt))) {
		throw new Error("macos_session_starter_receipt_drift: bundled session-starter.json differs from committed receipt");
	}

	const temp = fs.mkdtempSync(path.join(process.env.RUNNER_TEMP || os.tmpdir(), "dure-session-starter-"));
	try {
		unpack(bundledArchive, temp);
		const topLevel = fs.readdirSync(temp);
		if (topLevel.length !== 1 || topLevel[0] !== STARTER_APP) {
			throw new Error(`macos_session_starter_layout_unexpected: ${topLevel.join(", ") || "empty"}`);
		}
		const unpackedApp = path.join(temp, STARTER_APP);
		const program = path.join(unpackedApp, "Contents", "MacOS", STARTER_PROGRAM);
		if (!fs.existsSync(program)) {
			throw new Error("macos_session_starter_program_missing: archive has no Dure.app/Contents/MacOS/Dure");
		}
		const executables = machOExecutablesUnder(temp);
		if (executables.length !== 1 || executables[0] !== program) {
			throw new Error(
				`macos_session_starter_unexpected_executables: ${executables.map((file) => path.relative(temp, file)).join(", ") || "none"}`,
			);
		}
		const plist = info(unpackedApp);
		if (
			plist.CFBundleIdentifier !== STARTER_IDENTIFIER ||
			plist.CFBundleExecutable !== STARTER_PROGRAM ||
			plist.LSUIElement !== true
		) {
			throw new Error(
				`macos_session_starter_plist_unexpected: ${JSON.stringify({
					CFBundleIdentifier: plist.CFBundleIdentifier,
					CFBundleExecutable: plist.CFBundleExecutable,
					LSUIElement: plist.LSUIElement,
				})}`,
			);
		}
		const requirement = `=identifier "${STARTER_IDENTIFIER}" and anchor apple generic and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = "${team}"`;
		check("signature", "codesign", ["--verify", "--deep", "--strict", "--test-requirement", requirement, unpackedApp]);
		verifyMacosExecutables([program], check);
		check("ticket", "xcrun", ["stapler", "validate", unpackedApp]);
		check("gatekeeper", "spctl", ["--assess", "--type", "execute", "--verbose=2", unpackedApp]);
		const claimed = readEntitlements(program);
		if (Object.keys(claimed).length > 0) {
			throw new Error(`macos_session_starter_claims_entitlements: ${JSON.stringify(claimed)}`);
		}
		const uuid = readUuid(program);
		if (uuid !== receipt.build) {
			throw new Error(`macos_session_starter_build_drift: expected ${receipt.build}, got ${uuid}`);
		}
	} finally {
		fs.rmSync(temp, { recursive: true, force: true });
	}
}
