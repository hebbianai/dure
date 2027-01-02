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
import { isMachODylib, machOExecutablesUnder, verifyMacosExecutables } from "./macos-executable-signing.mjs";
import { developerIdTeam } from "./macos-signing-readiness.mjs";

export const SESSION_STARTER_RESOURCE_DIR = "resources/session-starter";
export const SESSION_STARTER_ARCHIVE = "session-starter.tar";
export const SESSION_STARTER_RECEIPT = "session-starter.json";
export const APP_LIBRARY_RELATIVE_PATH = "Contents/Frameworks/libdure_app.dylib";
const DISABLE_LIBRARY_VALIDATION = "com.apple.security.cs.disable-library-validation";

const STARTER_APP = "Dure.app";
const STARTER_PROGRAM = "Dure";
const STARTER_IDENTIFIER = "io.hebbian.ade";
const STARTER_PACKAGE_TYPE = "APPL";
const STARTER_SHORT_VERSION = "0.0.1";
const STARTER_BUNDLE_VERSION = "0";
const SHA256_RE = /^[0-9a-f]{64}$/;
const COMMIT_RE = /^[0-9a-f]{40}$/;
const UUID_RE = /^[\dA-F]{8}-[\dA-F]{4}-[\dA-F]{4}-[\dA-F]{4}-[\dA-F]{12}$/;

function systemCheck(stage, command, args) {
	const result = spawnSync(command, args, { encoding: "utf8" });
	if (result.error || result.status !== 0) {
		const detail =
			result.error?.message ||
			result.stderr?.trim() ||
			result.stdout?.trim() ||
			(result.signal ? `signal ${result.signal}` : `exit ${result.status}`);
		throw new Error(`macos_session_starter_${stage}_failed: ${detail}`);
	}
	return `${result.stdout}\n${result.stderr}`;
}

export function readBundleInfo(app) {
	const file = path.join(app, "Contents", "Info.plist");
	return JSON.parse(execFileSync("plutil", ["-convert", "json", "-o", "-", file], { encoding: "utf8" }));
}

export function readBuildUuid(program) {
	const out = execFileSync("xcrun", ["dwarfdump", "--uuid", program], { encoding: "utf8" });
	const matches = [...out.matchAll(/^UUID: ([\dA-F-]{36})\b/gm)];
	if (matches.length !== 1) throw new Error(`macos_session_starter_uuid_unreadable: ${program}`);
	return matches[0][1];
}

/** Reads the highest macOS minimum deployment target (`minos`) across every
 * slice in a Mach-O binary's `LC_BUILD_VERSION` or `LC_VERSION_MIN_MACOSX`
 * load commands. */
export function readMachoMinos(program, check = systemCheck) {
	const out = check("minos", "otool", ["-l", program]);
	const versions = [
		...[...out.matchAll(/^\s*minos\s+(\d+(?:\.\d+)*)\s*$/gm)].map((match) => match[1]),
		...[...out.matchAll(/LC_VERSION_MIN_MACOSX[\s\S]*?^\s*version\s+(\d+(?:\.\d+)*)\s*$/gm)].map(
			(match) => match[1],
		),
	];
	if (versions.length === 0) throw new Error(`macos_session_starter_minos_unreadable: ${program}`);
	let highest = versions[0];
	for (const version of versions.slice(1)) {
		if (!macosVersionAtMost(version, highest)) highest = version;
	}
	return highest;
}

/** Reads the highest macOS SDK version recorded in a Mach-O binary's
 * `LC_BUILD_VERSION` or `LC_VERSION_MIN_MACOSX` load commands. */
export function readMachoSdk(program, check = systemCheck) {
	const out = check("sdk", "otool", ["-l", program]);
	const versions = [...out.matchAll(/^\s*sdk\s+(\d+(?:\.\d+)*)\s*$/gm)].map((match) => match[1]);
	if (versions.length === 0) throw new Error(`macos_session_starter_sdk_unreadable: ${program}`);
	let highest = versions[0];
	for (const version of versions.slice(1)) {
		if (!macosVersionAtMost(version, highest)) highest = version;
	}
	return highest;
}

/** Reads the sorted architecture slices in a Mach-O binary (`lipo -archs`). */
export function readMachoArchs(program, check = systemCheck) {
	const out = check("archs", "lipo", ["-archs", program]).trim();
	const archs = out.split(/\s+/).filter(Boolean).sort();
	if (archs.length === 0) throw new Error(`macos_session_starter_archs_unreadable: ${program}`);
	return archs;
}

/** Compares dotted macOS version strings numerically (`"11.0" <= "15.0"`). */
export function macosVersionAtMost(actual, maximum) {
	const parse = (value) => value.split(".").map((part) => Number.parseInt(part, 10));
	const a = parse(actual);
	const b = parse(maximum);
	if (a.some(Number.isNaN) || b.some(Number.isNaN)) return false;
	const len = Math.max(a.length, b.length);
	for (let i = 0; i < len; i++) {
		const av = a[i] ?? 0;
		const bv = b[i] ?? 0;
		if (av !== bv) return av < bv;
	}
	return true;
}

/** Minimum macOS version declared by the app (`src-tauri/tauri.macos.conf.json`). */
export function readAppMinimumSystemVersion(sourceRoot) {
	const configPath = path.join(sourceRoot, "src-tauri", "tauri.macos.conf.json");
	if (!fs.existsSync(configPath)) return "11.0";
	const config = JSON.parse(fs.readFileSync(configPath, "utf8"));
	return config?.bundle?.macOS?.minimumSystemVersion || "11.0";
}

function validateArchivePaths(archive) {
	const entries = execFileSync("tar", ["-tf", archive], { encoding: "utf8" })
		.split(/\r?\n/)
		.filter((entry) => entry.length > 0);
	if (entries.length === 0) {
		throw new Error("macos_session_starter_archive_empty");
	}
	for (const entry of entries) {
		const normalized = entry.replace(/\/+$/, "");
		const segments = normalized.split("/");
		if (
			entry.startsWith("/") ||
			entry.includes("\\") ||
			segments.includes("..") ||
			(normalized !== STARTER_APP && !normalized.startsWith(`${STARTER_APP}/`))
		) {
			throw new Error(`macos_session_starter_archive_path_unexpected: ${entry}`);
		}
	}
}

function unpackArchive(archive, destination) {
	validateArchivePaths(archive);
	execFileSync("tar", ["-xf", archive, "-C", destination], { stdio: ["ignore", "pipe", "pipe"] });
}

function requireRegularTree(root) {
	const visit = (current) => {
		for (const name of fs.readdirSync(current).sort()) {
			const entry = path.join(current, name);
			const stat = fs.lstatSync(entry);
			if (stat.isSymbolicLink() || (!stat.isFile() && !stat.isDirectory())) {
				throw new Error(`macos_session_starter_entry_type_unexpected: ${path.relative(root, entry)}`);
			}
			if (stat.isDirectory()) visit(entry);
		}
	};
	visit(root);
}

function requireRegularFile(file, errorCode) {
	let stat;
	try {
		stat = fs.lstatSync(file);
	} catch {
		throw new Error(`${errorCode}: ${file}`);
	}
	if (!stat.isFile()) {
		throw new Error(`${errorCode}: ${file}`);
	}
}

function sha256Hex(bytes) {
	return createHash("sha256").update(bytes).digest("hex");
}

function stripTrailingSlashes(value) {
	return typeof value === "string" ? value.replace(/\/+$/, "") : "";
}

/** Whether the source in `root` bundles the pre-signed session starter. A
 * release's checks come from main, and its source can be older than this file. */
export function carriesSessionStarter(root) {
	const configPath = path.join(root, "src-tauri", "tauri.macos.conf.json");
	if (!fs.existsSync(configPath)) return false;
	const config = JSON.parse(fs.readFileSync(configPath, "utf8"));
	const files = config?.bundle?.macOS?.files ?? {};
	return Object.entries(files).some(
		([destination, source]) =>
			stripTrailingSlashes(source) === SESSION_STARTER_RESOURCE_DIR ||
			stripTrailingSlashes(destination) === `Resources/${SESSION_STARTER_RESOURCE_DIR}`,
	);
}

/** Whether the source in `root` builds `Dure.app` with the shared executable
 * layout: carries the pre-signed starter, exports `dure_app_run`, and includes
 * `src-tauri/Info.plist` (introduced with the shared-executable release switch,
 * so PR 1's pre-cutover commit with the old macOS 15-only starter stays on the
 * monolithic path). */
export function carriesSharedExecutable(root) {
	if (!carriesSessionStarter(root)) return false;
	const libPath = path.join(root, "src-tauri", "src", "lib.rs");
	const appInfoPlist = path.join(root, "src-tauri", "Info.plist");
	return (
		fs.existsSync(appInfoPlist) &&
		fs.existsSync(libPath) &&
		fs.readFileSync(libPath, "utf8").includes('pub extern "C" fn dure_app_run')
	);
}

/** Reads and validates `session-starter.json`. */
export function readSessionStarterReceipt(file) {
	requireRegularFile(file, "macos_session_starter_receipt_missing");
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
		sharedExecutable = null,
		sourceRoot,
		identity,
		check = systemCheck,
		readEntitlements = signedEntitlements,
		info = readBundleInfo,
		readUuid = readBuildUuid,
		readMinos = (file) => readMachoMinos(file, check),
		readArchs = (file) => readMachoArchs(file, check),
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
	requireRegularFile(sourceArchive, "macos_session_starter_source_missing");
	const sourceBytes = fs.readFileSync(sourceArchive);
	const sourceSha = sha256Hex(sourceBytes);
	if (sourceSha !== receipt.sha256) {
		throw new Error(`macos_session_starter_source_drift: expected ${receipt.sha256}, got ${sourceSha}`);
	}

	const bundledDir = path.join(app, "Contents", "Resources", SESSION_STARTER_RESOURCE_DIR);
	const bundledArchive = path.join(bundledDir, SESSION_STARTER_ARCHIVE);
	const bundledReceipt = path.join(bundledDir, SESSION_STARTER_RECEIPT);
	requireRegularFile(bundledArchive, "macos_session_starter_missing");
	requireRegularFile(bundledReceipt, "macos_session_starter_receipt_missing");
	const bundledEntries = fs.readdirSync(bundledDir).sort();
	if (
		bundledEntries.length !== 2 ||
		bundledEntries[0] !== SESSION_STARTER_RECEIPT ||
		bundledEntries[1] !== SESSION_STARTER_ARCHIVE
	) {
		throw new Error(`macos_session_starter_bundle_entries_unexpected: ${bundledEntries.join(", ")}`);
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
		requireRegularTree(temp);
		const unpackedApp = path.join(temp, STARTER_APP);
		if (!fs.lstatSync(unpackedApp).isDirectory()) {
			throw new Error("macos_session_starter_layout_unexpected: Dure.app is not a directory");
		}
		const program = path.join(unpackedApp, "Contents", "MacOS", STARTER_PROGRAM);
		requireRegularFile(program, "macos_session_starter_program_missing");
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
			plist.CFBundlePackageType !== STARTER_PACKAGE_TYPE ||
			plist.CFBundleShortVersionString !== STARTER_SHORT_VERSION ||
			plist.CFBundleVersion !== STARTER_BUNDLE_VERSION ||
			plist.LSUIElement !== true
		) {
			throw new Error(
				`macos_session_starter_plist_unexpected: ${JSON.stringify({
					CFBundleIdentifier: plist.CFBundleIdentifier,
					CFBundleExecutable: plist.CFBundleExecutable,
					CFBundlePackageType: plist.CFBundlePackageType,
					CFBundleShortVersionString: plist.CFBundleShortVersionString,
					CFBundleVersion: plist.CFBundleVersion,
					LSUIElement: plist.LSUIElement,
				})}`,
			);
		}
		const requirement =
			`=identifier "${STARTER_IDENTIFIER}" and anchor apple generic` +
			" and certificate 1[field.1.2.840.113635.100.6.2.6]" +
			" and certificate leaf[field.1.2.840.113635.100.6.1.13]" +
			` and certificate leaf[subject.OU] = "${team}"`;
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
		const frameworksDir = path.join(app, "Contents", "Frameworks");
		let frameworksStat = null;
		try {
			frameworksStat = fs.lstatSync(frameworksDir);
		} catch {}
		if (frameworksStat && !frameworksStat.isDirectory()) {
			throw new Error("macos_shared_executable_library_invalid: Contents/Frameworks is not a real directory");
		}
		const appLibrary = path.join(app, APP_LIBRARY_RELATIVE_PATH);
		let libStat = null;
		try {
			libStat = fs.lstatSync(appLibrary);
		} catch {}
		const usesSharedExecutable = sharedExecutable ?? libStat !== null;
		if (usesSharedExecutable) {
			if (!libStat) {
				throw new Error(`macos_shared_executable_library_missing: ${APP_LIBRARY_RELATIVE_PATH}`);
			}
			if (!libStat.isFile() || !isMachODylib(appLibrary)) {
				throw new Error(`macos_shared_executable_library_invalid: ${APP_LIBRARY_RELATIVE_PATH}`);
			}
			const libEntitlements = Object.keys(readEntitlements(appLibrary));
			if (libEntitlements.length > 0) {
				throw new Error(
					`macos_shared_executable_library_claims_entitlements: ${libEntitlements.join(", ")}`,
				);
			}
			const appPlist = info(app);
			if (
				typeof appPlist.NSLocalNetworkUsageDescription !== "string" ||
				appPlist.NSLocalNetworkUsageDescription.trim() === ""
			) {
				throw new Error("macos_shared_executable_app_usage_description_missing");
			}
			const appExeName = appPlist.CFBundleExecutable || "dure";
			const appProgram = path.join(app, "Contents", "MacOS", appExeName);
			requireRegularFile(appProgram, "macos_shared_executable_app_program_missing");
			const appMainEntitlements = readEntitlements(appProgram);
			if (DISABLE_LIBRARY_VALIDATION in appMainEntitlements) {
				throw new Error(
					`macos_distribution_library_validation_disabled: ${appExeName} claims ${DISABLE_LIBRARY_VALIDATION}`,
				);
			}
			const appUuid = readUuid(appProgram);
			if (appUuid !== receipt.build) {
				throw new Error(
					`macos_shared_executable_uuid_mismatch: app ${appUuid} differs from starter ${receipt.build}`,
				);
			}
			const maxMinos = appPlist.LSMinimumSystemVersion || readAppMinimumSystemVersion(sourceRoot);
			const starterMinos = readMinos(program);
			if (!macosVersionAtMost(starterMinos, maxMinos)) {
				throw new Error(
					`macos_shared_executable_minos_too_new: starter minos ${starterMinos} exceeds app minimum ${maxMinos}`,
				);
			}
			const libraryMinos = readMinos(appLibrary);
			if (!macosVersionAtMost(libraryMinos, maxMinos)) {
				throw new Error(
					`macos_shared_executable_library_minos_too_new: library minos ${libraryMinos} exceeds app minimum ${maxMinos}`,
				);
			}
			if (plist.LSMinimumSystemVersion && !macosVersionAtMost(plist.LSMinimumSystemVersion, maxMinos)) {
				throw new Error(
					`macos_shared_executable_plist_minos_too_new: starter LSMinimumSystemVersion ${plist.LSMinimumSystemVersion} exceeds app minimum ${maxMinos}`,
				);
			}
			const starterArchs = readArchs(program);
			const appArchs = readArchs(appProgram);
			if (starterArchs.join(",") !== appArchs.join(",")) {
				throw new Error(
					`macos_shared_executable_archs_mismatch: starter [${starterArchs.join(",")}] differs from app [${appArchs.join(",")}]`,
				);
			}
			const libraryArchs = readArchs(appLibrary);
			if (libraryArchs.join(",") !== appArchs.join(",")) {
				throw new Error(
					`macos_shared_executable_library_archs_mismatch: library [${libraryArchs.join(",")}] differs from app [${appArchs.join(",")}]`,
				);
			}
		}
	} finally {
		fs.rmSync(temp, { recursive: true, force: true });
	}
}
