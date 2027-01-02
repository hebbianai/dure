import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { developerIdTeam } from "./macos-signing-readiness.mjs";

const developerId = "=anchor apple generic and certificate leaf[field.1.2.840.113635.100.6.1.13] exists";

/** Seal owned staged copies once, after source stabilization and before hashing. */
export function signMacosExecutables(files, identity) {
	if (!developerIdTeam(identity)) throw new Error("macos_distribution_developer_id_required");
	for (const file of files) {
		if (!fs.lstatSync(file).isFile()) throw new Error(`macos_signing_regular_file_required: ${file}`);
	}
	for (const file of files) {
		execFileSync("codesign", ["--force", "--sign", identity, "--options", "runtime", "--timestamp", file], { stdio: "inherit" });
	}
}

/** Sealing changes bytes, so an already sealed copy must be recognized, not re-sealed. */
export function isDeveloperIdSigned(file) {
	try {
		execFileSync("codesign", ["--verify", "--strict", "--test-requirement", developerId, file], { stdio: "ignore" });
		return true;
	} catch {
		return false;
	}
}

function isMachOOfType(file, expectedFiletype, { requireAllSlices = false } = {}) {
	const descriptor = fs.openSync(file, "r");
	try {
		const size = fs.fstatSync(descriptor).size;
		const read = (offset, length) => {
			if (!Number.isSafeInteger(offset) || offset < 0 || offset + length > size) throw new Error(`macos_executable_header_invalid: ${file}`);
			const bytes = Buffer.alloc(length);
			if (fs.readSync(descriptor, bytes, 0, length, offset) !== length) throw new Error(`macos_executable_header_incomplete: ${file}`);
			return bytes;
		};
		if (size < 4) return false;
		const thin = (offset) => {
			const header = read(offset, 16);
			const magic = header.readUInt32BE(0);
			if (magic === 0xfeedface || magic === 0xfeedfacf) return header.readUInt32BE(12) === expectedFiletype;
			if (magic === 0xcefaedfe || magic === 0xcffaedfe) return header.readUInt32LE(12) === expectedFiletype;
			throw new Error(`macos_executable_architecture_invalid: ${file}`);
		};
		const magic = read(0, 4).readUInt32BE(0);
		if ([0xfeedface, 0xfeedfacf, 0xcefaedfe, 0xcffaedfe].includes(magic)) return thin(0);
		if (![0xcafebabe, 0xcafebabf, 0xbebafeca, 0xbfbafeca].includes(magic)) return false;
		const little = magic === 0xbebafeca || magic === 0xbfbafeca;
		const wide = magic === 0xcafebabf || magic === 0xbfbafeca;
		const header = read(0, 8);
		const count = little ? header.readUInt32LE(4) : header.readUInt32BE(4);
		if (count < 1 || count > 128) throw new Error(`macos_executable_architecture_count_invalid: ${file}`);
		let matched = requireAllSlices;
		for (let index = 0; index < count; index++) {
			const architecture = read(8 + index * (wide ? 32 : 20), wide ? 32 : 20);
			const offset = wide
				? Number(little ? architecture.readBigUInt64LE(8) : architecture.readBigUInt64BE(8))
				: little ? architecture.readUInt32LE(8) : architecture.readUInt32BE(8);
			const sliceMatches = thin(offset);
			matched = requireAllSlices ? matched && sliceMatches : sliceMatches || matched;
		}
		return matched;
	} finally {
		fs.closeSync(descriptor);
	}
}

/** Whether `file` is a Mach-O executable (`MH_EXECUTE`). */
export function isMachOExecutable(file) {
	return isMachOOfType(file, 2);
}

/** Whether `file` is a Mach-O dynamic library (`MH_DYLIB`) across every slice. */
export function isMachODylib(file) {
	return isMachOOfType(file, 6, { requireAllSlices: true });
}

function requireProtection(description, label, { requireLibraryValidation = false } = {}) {
	const flags = /^CodeDirectory .*flags=0x[\da-f]+\(([^)]*)\)/im.exec(description)?.[1]?.split(",");
	if (!flags?.includes("runtime")) throw new Error(`macos_distribution_${label}_hardened_runtime_required`);
	if (requireLibraryValidation && !flags.includes("library-validation")) {
		throw new Error(`macos_distribution_${label}_library_validation_required`);
	}
	if (!/^Timestamp=.+$/m.test(description)) throw new Error(`macos_distribution_${label}_secure_timestamp_required`);
}

/** Resource executables are sealed as data by the outer app signature.
 * When the app uses the shared executable layout (`Contents/Frameworks/libdure_app.dylib`),
 * that library must be a regular Mach-O dylib signed by the same Developer ID team
 * with hardened runtime and a secure timestamp, and the app itself must carry
 * both `runtime` and `library-validation` (`CS_REQUIRE_LV`) flags. */
export function verifyMacosAppCode(app, identity, check) {
	const team = developerIdTeam(identity);
	if (!team) throw new Error("macos_distribution_developer_id_required");
	const teamRequirement = `${developerId} and certificate leaf[subject.OU] = "${team}"`;
	check("app_signature", "codesign", ["--verify", "--deep", "--strict", "--test-requirement", teamRequirement, app]);
	const appDescription = check("app_identity", "codesign", ["--display", "--verbose=4", app]);
	requireProtection(appDescription, "app");
	const hasSharedLibrary = verifyMacosAppLibrary(app, teamRequirement, check);
	if (hasSharedLibrary) {
		requireProtection(appDescription, "app", { requireLibraryValidation: true });
	}
	verifyMacosExecutables(machOExecutablesUnder(path.join(app, "Contents", "Resources")), check);
}

/** When `Contents/Frameworks/libdure_app.dylib` is present, proves it is a
 * regular Mach-O dylib signed by `teamRequirement` with hardened runtime and
 * secure timestamp. */
export function verifyMacosAppLibrary(app, teamRequirement, check) {
	const frameworksDir = path.join(app, "Contents", "Frameworks");
	let frameworksStat;
	try {
		frameworksStat = fs.lstatSync(frameworksDir);
	} catch {
		return false;
	}
	if (!frameworksStat.isDirectory()) {
		throw new Error(`macos_distribution_app_library_invalid: ${frameworksDir} is not a real directory`);
	}
	const library = path.join(frameworksDir, "libdure_app.dylib");
	let stat;
	try {
		stat = fs.lstatSync(library);
	} catch {
		return false;
	}
	if (!stat.isFile() || !isMachODylib(library)) {
		throw new Error(`macos_distribution_app_library_invalid: ${library}`);
	}
	check("app_library_signature", "codesign", ["--verify", "--strict", "--all-architectures", "--test-requirement", teamRequirement, library]);
	requireProtection(check("app_library_identity", "codesign", ["--display", "--verbose=4", library]), "app_library");
	return true;
}

/** Programs that no app signature vouches for: each has a Developer ID, the
 * hardened runtime and a secure timestamp of its own. */
export function verifyMacosExecutables(files, check) {
	for (const file of files) {
		// Vendor-signed Node keeps its own valid Developer ID and entitlements.
		check("resource_signature", "codesign", ["--verify", "--strict", "--all-architectures", "--test-requirement", developerId, file]);
		requireProtection(check("resource_identity", "codesign", ["--display", "--verbose=4", file]), "resource");
	}
}

/** Every Mach-O executable under `directory`, in a stable order. Links are
 * not followed. */
export function machOExecutablesUnder(directory) {
	const found = [];
	const visit = (current) => {
		for (const name of fs.readdirSync(current).sort()) {
			const file = path.join(current, name);
			const stat = fs.lstatSync(file);
			if (stat.isDirectory()) visit(file);
			else if (stat.isFile() && isMachOExecutable(file)) found.push(file);
		}
	};
	visit(directory);
	return found;
}
