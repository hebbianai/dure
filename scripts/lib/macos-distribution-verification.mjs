import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { isDeepStrictEqual } from "node:util";
import { developerIdTeam } from "./macos-signing-readiness.mjs";
import { HOST_TOOLS, HOST_TOOLS_ROOT } from "./host-tools.mjs";
import { isMachODylib, machOExecutablesUnder, verifyMacosAppCode, verifyMacosExecutables } from "./macos-executable-signing.mjs";

const DISABLE_LIBRARY_VALIDATION = "com.apple.security.cs.disable-library-validation";
const APP_LIBRARY_RELATIVE = path.join("Contents", "Frameworks", "libdure_app.dylib");
const PACKAGED_VENDOR_NODE_RE = /^Contents\/Resources\/resources\/dure-cli\/(?:versions\/[^/]+|current|bin)\/(?:bin\/)?node$/;

/** OpenJS Foundation's official macOS `node` runtime ships with its own
 * vendor signature and `disable-library-validation` for native addons. It is
 * still checked for leaked Dure entitlements (`keychain-access-groups`, etc.). */
function isPackagedVendorNode(app, file) {
	const relative = path.relative(app, file).split(path.sep).join("/");
	return PACKAGED_VENDOR_NODE_RE.test(relative);
}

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
	acceptApp(assets.app, identity, check);
	check("dmg_signature", "codesign", [
		"--verify", "--strict", "--test-requirement", requirement, assets.dmg,
	]);
	return Object.freeze({ appSignature: true, hardenedRuntime: true, appTicket: true, gatekeeper: true, dmgSignature: true });
}

/** Apple's acceptance of one copy of the app: its code, nested code and
 * hardened runtime, its stapled ticket, and Gatekeeper. */
function acceptApp(app, identity, check) {
	verifyMacosAppCode(app, identity, check);
	check("app_ticket", "xcrun", ["stapler", "validate", app]);
	check("app_gatekeeper", "spctl", ["--assess", "--type", "execute", "--verbose=2", app]);
}

/** The app as people receive it passes the same acceptance as the build's
 * copy (#1441): unpacked from the updater archive the way the updater does
 * it, dropping the archive's first path part into a fresh folder, and as the
 * DMG holds it, read-only. */
export function verifyDistributedCopies(assets, identity, check = systemCheck) {
	const temp = fs.mkdtempSync(path.join(process.env.RUNNER_TEMP || os.tmpdir(), "dure-distributed-"));
	const updated = path.join(temp, "updated", path.basename(assets.app));
	const mount = path.join(temp, "mount");
	let mounted = false;
	try {
		fs.mkdirSync(updated, { recursive: true });
		check("archive_unpack", "tar", ["-xzf", assets.tarball, "-C", updated, "--strip-components", "1"]);
		acceptCopy("archive", updated, identity, check);
		fs.mkdirSync(mount);
		check("dmg_attach", "hdiutil", ["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint", mount, assets.dmg]);
		mounted = true;
		acceptCopy("dmg", path.join(mount, path.basename(assets.app)), identity, check);
	} finally {
		fs.rmSync(path.join(temp, "updated"), { recursive: true, force: true });
		// Only an empty folder is removed: a volume that stays mounted is left alone.
		if (!mounted || detached(mount, check)) {
			if (fs.existsSync(mount)) fs.rmdirSync(mount);
			fs.rmdirSync(temp);
		}
	}
}

function detached(mount, check) {
	try {
		check("dmg_detach", "hdiutil", ["detach", mount, "-quiet"]);
		return true;
	} catch {
		return false;
	}
}

function acceptCopy(label, app, identity, check) {
	try {
		acceptApp(app, identity, check);
	} catch (error) {
		throw new Error(`macos_distribution_${label}_copy_refused: ${error.message}`);
	}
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

/** The programs a Mac Host gets are files of the release, outside the app
 * whose checks cover its own (#4117): each one in `archive` is a Mac program
 * signed as those are, and claims no entitlement. */
export function verifyMacosHostTools(archive, check = systemCheck, readEntitlements = signedEntitlements) {
	const unpacked = fs.mkdtempSync(path.join(os.tmpdir(), "dure-mac-host-tools-"));
	try {
		check("host_tools_unpack", "tar", ["-xzf", archive, "-C", unpacked]);
		const programs = machOExecutablesUnder(unpacked);
		const names = programs.map((file) => path.relative(unpacked, file)).sort();
		if (!isDeepStrictEqual(names, Object.keys(HOST_TOOLS).map((name) => path.join(HOST_TOOLS_ROOT, name)).sort())) {
			throw new Error(`macos_distribution_host_tools_not_programs: found ${names.join(", ") || "none"}`);
		}
		verifyMacosExecutables(programs, check);
		for (const file of programs) {
			const claimed = Object.keys(readEntitlements(file));
			if (claimed.length > 0) {
				throw new Error(`macos_distribution_entitlement_leak: ${path.basename(file)} claims ${claimed.join(", ")}`);
			}
		}
	} finally {
		fs.rmSync(unpacked, { recursive: true, force: true });
	}
}

/** The keychain entitlement (#1441) is on the main executable and nowhere
 * else in the bundle, with the profile the release checked embedded beside
 * it. A release without it carries no entitlements and no profile, as before.
 * Library validation may never be disabled on the app or its bundled library,
 * and `Contents/Frameworks/libdure_app.dylib` (when present) must claim no
 * entitlements (#4060).
 * `expected` is `{ entitlements, profilePath }`, or null for that release. */
export function verifyReleaseEntitlements(assets, expected, readEntitlements = signedEntitlements) {
	const claimed = expected?.entitlements ?? {};
	const main = readEntitlements(assets.executable);
	if (DISABLE_LIBRARY_VALIDATION in main) {
		throw new Error(
			`macos_distribution_library_validation_disabled: ${path.relative(assets.app, assets.executable)} claims ${DISABLE_LIBRARY_VALIDATION}`,
		);
	}
	if (!isDeepStrictEqual(main, claimed)) {
		throw new Error(
			`macos_distribution_entitlements_drift: the main executable claims ${JSON.stringify(main)}, expected ${JSON.stringify(claimed)}`,
		);
	}
	const frameworksDir = path.join(assets.app, "Contents", "Frameworks");
	let frameworksStat = null;
	try {
		frameworksStat = fs.lstatSync(frameworksDir);
	} catch {}
	if (frameworksStat) {
		if (!frameworksStat.isDirectory()) {
			throw new Error("macos_distribution_app_library_invalid: Contents/Frameworks is not a real directory");
		}
		const appLibrary = path.join(assets.app, APP_LIBRARY_RELATIVE);
		let appLibraryStat = null;
		try {
			appLibraryStat = fs.lstatSync(appLibrary);
		} catch {}
		if (appLibraryStat) {
			if (!appLibraryStat.isFile() || !isMachODylib(appLibrary)) {
				throw new Error(`macos_distribution_app_library_invalid: ${APP_LIBRARY_RELATIVE}`);
			}
			const libraryEntitlements = Object.keys(readEntitlements(appLibrary));
			if (libraryEntitlements.length > 0) {
				throw new Error(
					`macos_distribution_entitlement_leak: ${APP_LIBRARY_RELATIVE} claims ${libraryEntitlements.join(", ")}; bundled app library may claim none`,
				);
			}
		}
	}
	const embedded = path.join(assets.app, "Contents", "embedded.provisionprofile");
	if (!expected) {
		if (fs.existsSync(embedded)) {
			throw new Error("macos_distribution_profile_unexpected: a release without the entitlement embeds a provisioning profile");
		}
	} else if (!fs.existsSync(embedded) || !fs.readFileSync(embedded).equals(fs.readFileSync(expected.profilePath))) {
		throw new Error("macos_distribution_profile_drift: Contents/embedded.provisionprofile is not the profile the release checked");
	}
	const keys = Object.keys(claimed);
	for (const file of machOExecutablesUnder(path.join(assets.app, "Contents"))) {
		if (file === assets.executable) continue;
		const nested = readEntitlements(file);
		if (!isPackagedVendorNode(assets.app, file) && DISABLE_LIBRARY_VALIDATION in nested) {
			throw new Error(
				`macos_distribution_library_validation_disabled: ${path.relative(assets.app, file)} claims ${DISABLE_LIBRARY_VALIDATION}`,
			);
		}
		if (keys.length > 0) {
			const leaked = Object.keys(nested).filter((key) => keys.includes(key));
			if (leaked.length > 0) {
				throw new Error(
					`macos_distribution_entitlement_leak: ${path.relative(assets.app, file)} claims ${leaked.join(", ")}; only the main executable may`,
				);
			}
		}
	}
}
