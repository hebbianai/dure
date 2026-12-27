import fs from "node:fs";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { createHash, randomBytes } from "node:crypto";

import {
	absoluteProgramPath,
	ownedDirectory,
	privateDirectory,
	privateFile,
	safeExecutable,
	sameOpenFile,
	setPrivateMode,
	spawnSync,
} from "./program-launch.mjs";

const ARTIFACT_SCHEMA = "dure-claude-runtime-artifact/v1";
const executableFile = (target) => target.startsWith("win32-") ? "claude.exe" : "claude";
const MANIFEST_FILE = "manifest.json";
const MAX_EXECUTABLE_BYTES = 512n * 1024n * 1024n;
const MAX_MANIFEST_BYTES = 16n * 1024n;
const VERSION_PATTERN = /^\d+\.\d+\.\d+$/u;
const DIGEST_PATTERN = /^sha256:[0-9a-f]{64}$/u;
const capabilities = new WeakMap();

function runtimeError(reason, cause) {
	const error = new Error(`dure_claude_runtime_${reason}`, cause === undefined ? {} : { cause });
	error.code = "DURE_CLAUDE_RUNTIME_CONTRACT";
	error.eligibility = "chat_ineligible";
	error.reason = reason;
	return error;
}

function exactVersion(value, reason) {
	if (typeof value !== "string" || !VERSION_PATTERN.test(value)) {
		throw runtimeError(reason);
	}
	return value;
}

function exactTarget(value) {
	if (
		typeof value !== "string" ||
		!/^(?:(?:darwin|win32)-(?:arm64|x64)|linux-(?:arm64|x64)-(?:gnu|musl))$/u.test(value)
	) {
		throw runtimeError("target_invalid");
	}
	return value;
}

function absolutePath(value, reason) {
	if (!absoluteProgramPath(value) || value.includes("\0")) throw runtimeError(reason);
	// Windows accepts both separators. Preserve the check for non-canonical paths.
	if (process.platform === "win32") value = value.replaceAll("/", "\\");
	if (path.normalize(value) !== value) throw runtimeError(reason);
	return value;
}

function ownerDirectory(target, reason, missingReason = reason) {
	let metadata;
	try {
		metadata = fs.lstatSync(target, { bigint: true });
	} catch (error) {
		if (error?.code === "ENOENT") throw runtimeError(missingReason);
		throw runtimeError(reason);
	}
	if (!privateDirectory(metadata)) {
		throw runtimeError(reason);
	}
	return target;
}

function ensureOwnerDirectory(target, reason) {
	try {
		fs.mkdirSync(target, { mode: 0o700 });
	} catch (error) {
		if (error?.code !== "EEXIST") throw runtimeError(reason);
	}
	return ownerDirectory(target, reason);
}

function exactKeys(value, expected, reason) {
	if (!value || typeof value !== "object" || Array.isArray(value)) {
		throw runtimeError(reason);
	}
	const actual = Object.keys(value).sort();
	const sortedExpected = [...expected].sort();
	if (
		actual.length !== sortedExpected.length ||
		actual.some((key, index) => key !== sortedExpected[index])
	) {
		throw runtimeError(reason);
	}
	return value;
}

function tuplePaths({ claudeCodeVersion, runtimeRoot, sdkVersion, target }) {
	runtimeRoot = absolutePath(runtimeRoot, "root_invalid");
	sdkVersion = exactVersion(sdkVersion, "sdk_version_invalid");
	claudeCodeVersion = exactVersion(claudeCodeVersion, "claude_code_version_invalid");
	target = exactTarget(target);
	const sdkDirectory = path.join(runtimeRoot, `sdk-${sdkVersion}`);
	const versionDirectory = path.join(sdkDirectory, `cli-${claudeCodeVersion}`);
	const tupleDirectory = path.join(versionDirectory, target);
	return Object.freeze({
		executablePath: path.join(tupleDirectory, executableFile(target)),
		manifestPath: path.join(tupleDirectory, MANIFEST_FILE),
		runtimeRoot,
		sdkDirectory,
		tupleDirectory,
		versionDirectory,
	});
}

function executableMetadata(metadata, { managed, reason }) {
	if (!safeExecutable(metadata, { managed, max: MAX_EXECUTABLE_BYTES })) {
		throw runtimeError(reason);
	}
	return metadata;
}

function fileIdentity(metadata, sha256) {
	return Object.freeze({
		changedNanoseconds: (metadata.ctimeNs % 1_000_000_000n).toString(),
		changedSeconds: (metadata.ctimeNs / 1_000_000_000n).toString(),
		device: metadata.dev.toString(),
		inode: metadata.ino.toString(),
		modifiedNanoseconds: (metadata.mtimeNs % 1_000_000_000n).toString(),
		modifiedSeconds: (metadata.mtimeNs / 1_000_000_000n).toString(),
		sha256,
		size: metadata.size.toString(),
	});
}

function sameFileIdentity(left, right) {
	return [
		"changedNanoseconds",
		"changedSeconds",
		"device",
		"inode",
		"modifiedNanoseconds",
		"modifiedSeconds",
		"sha256",
		"size",
	].every((key) => left[key] === right[key]);
}

async function hashExecutable(target, { managed, reason }) {
	let handle;
	try {
		// Windows has no O_NOFOLLOW. Check the name before opening and again after hashing.
		if (process.platform === "win32") {
			executableMetadata(fs.lstatSync(target, { bigint: true }), { managed, reason });
		}
		handle = await fs.promises.open(
			target,
			fs.constants.O_RDONLY | (fs.constants.O_NOFOLLOW ?? 0),
		);
		const before = executableMetadata(await handle.stat({ bigint: true }), {
			managed,
			reason,
		});
		const digest = createHash("sha256");
		for await (const chunk of handle.createReadStream({ autoClose: false })) {
			digest.update(chunk);
		}
		const after = executableMetadata(await handle.stat({ bigint: true }), {
			managed,
			reason,
		});
		const linked = executableMetadata(fs.lstatSync(target, { bigint: true }), {
			managed,
			reason,
		});
		if (
			!sameOpenFile(before, after) ||
			!sameOpenFile(after, linked) ||
			after.ctimeNs !== linked.ctimeNs
		) {
			throw runtimeError(reason);
		}
		return fileIdentity(linked, `sha256:${digest.digest("hex")}`);
	} catch (error) {
		if (error?.code === "DURE_CLAUDE_RUNTIME_CONTRACT") throw error;
		throw runtimeError(reason);
	} finally {
		await handle?.close().catch(() => {});
	}
}

async function readManifest(target) {
	let handle;
	const limits = { min: 1, max: MAX_MANIFEST_BYTES, single: true };
	try {
		if (process.platform === "win32" && !privateFile(fs.lstatSync(target, { bigint: true }), limits)) {
			throw runtimeError("manifest_unsafe");
		}
		handle = await fs.promises.open(
			target,
			fs.constants.O_RDONLY | (fs.constants.O_NOFOLLOW ?? 0),
		);
		const before = await handle.stat({ bigint: true });
		if (!privateFile(before, limits)) {
			throw runtimeError("manifest_unsafe");
		}
		const source = await handle.readFile({ encoding: "utf8" });
		const after = await handle.stat({ bigint: true });
		const linked = fs.lstatSync(target, { bigint: true });
		if (linked.isSymbolicLink() || !sameOpenFile(before, after) || !sameOpenFile(after, linked)) {
			throw runtimeError("manifest_replaced");
		}
		let manifest;
		try {
			manifest = JSON.parse(source);
		} catch {
			throw runtimeError("manifest_invalid");
		}
		return exactKeys(
			manifest,
			[
				"claudeCodeVersion",
				"executable",
				"executableSha256",
				"schema",
				"sdkVersion",
				"target",
			],
			"manifest_invalid",
		);
	} catch (error) {
		if (error?.code === "DURE_CLAUDE_RUNTIME_CONTRACT") throw error;
		throw runtimeError("manifest_unsafe");
	} finally {
		await handle?.close().catch(() => {});
	}
}

function validateTupleDirectories(paths) {
	ownerDirectory(paths.runtimeRoot, "root_unsafe", "root_unavailable");
	ownerDirectory(paths.sdkDirectory, "sdk_directory_unsafe", "artifact_unavailable");
	ownerDirectory(paths.versionDirectory, "version_directory_unsafe", "artifact_unavailable");
	ownerDirectory(paths.tupleDirectory, "tuple_directory_unsafe", "artifact_unavailable");
}

async function loadDescriptor(configuration) {
	const paths = tuplePaths(configuration);
	validateTupleDirectories(paths);
	const manifest = await readManifest(paths.manifestPath);
	if (
		manifest.schema !== ARTIFACT_SCHEMA ||
		manifest.sdkVersion !== configuration.sdkVersion ||
		manifest.claudeCodeVersion !== configuration.claudeCodeVersion ||
		manifest.target !== configuration.target ||
		manifest.executable !== executableFile(configuration.target) ||
		typeof manifest.executableSha256 !== "string" ||
		!DIGEST_PATTERN.test(manifest.executableSha256)
	) {
		throw runtimeError("manifest_mismatch");
	}
	const executableIdentity = await hashExecutable(paths.executablePath, {
		managed: true,
		reason: "executable_unsafe",
	});
	if (executableIdentity.sha256 !== manifest.executableSha256) {
		throw runtimeError("executable_digest_mismatch");
	}
	return Object.freeze({
		claudeCodeVersion: configuration.claudeCodeVersion,
		executableIdentity,
		executablePath: paths.executablePath,
		manifestPath: paths.manifestPath,
		runtimeRoot: paths.runtimeRoot,
		schema: ARTIFACT_SCHEMA,
		sdkVersion: configuration.sdkVersion,
		target: configuration.target,
	});
}

function capability(descriptor) {
	const value = Object.freeze({
		claudeCodeVersion: descriptor.claudeCodeVersion,
		executablePath: descriptor.executablePath,
		executableSha256: descriptor.executableIdentity.sha256,
		sdkVersion: descriptor.sdkVersion,
		target: descriptor.target,
	});
	capabilities.set(value, descriptor);
	return value;
}

// A scanner can still have the new executable open. Cleanup is best effort
// and must never replace the outcome of verification, install or download.
export function safeRemoveStaging(target) {
	try {
		if (!ownedDirectory(fs.lstatSync(target, { bigint: true }))) return;
		fs.rmSync(target, { force: true, recursive: true, maxRetries: 5, retryDelay: 100 });
	} catch {
		// The folder may already be gone or still in use.
	}
}

async function renameRuntimePath(from, to, { platform, publish = false }) {
	for (let retries = 0; ; retries += 1) {
		try {
			fs.renameSync(from, to);
			return;
		} catch (error) {
			if (publish && ["EEXIST", "ENOTEMPTY"].includes(error?.code)) return;
			if (platform !== "win32" || !["EPERM", "EACCES", "EBUSY"].includes(error?.code)) {
				throw error;
			}
			// Windows also reports a competing install as a sharing violation.
			// Leave its tuple in place for the normal verification below.
			let raced = fs.existsSync(to);
			if (!raced && retries < 30) {
				await delay(100);
				raced = fs.existsSync(to);
				if (!raced) continue;
			}
			if (publish && raced) return;
			throw error;
		}
	}
}

function syncDirectory(target) {
	// Node can't open a directory for fsync on Windows.
	if (process.platform === "win32") return;
	const descriptor = fs.openSync(target, fs.constants.O_RDONLY);
	try {
		fs.fsyncSync(descriptor);
	} finally {
		fs.closeSync(descriptor);
	}
}

function exactVersionOutput(source, claudeCodeVersion, runtimeRoot, runVersion) {
	const verificationRoot = path.join(
		runtimeRoot,
		`.verify-${process.pid}-${randomBytes(8).toString("hex")}`,
	);
	ensureOwnerDirectory(verificationRoot, "verification_directory_unsafe");
	try {
		const environment = {
			...(process.platform === "win32" && {
				SystemRoot: process.env.SystemRoot,
				USERPROFILE: verificationRoot,
				APPDATA: path.join(verificationRoot, "Roaming"),
				LOCALAPPDATA: path.join(verificationRoot, "Local"),
				TEMP: verificationRoot,
				TMP: verificationRoot,
			}),
			CLAUDE_CONFIG_DIR: path.join(verificationRoot, "config"),
			DISABLE_AUTOUPDATER: "1",
			HOME: verificationRoot,
			PATH: process.env.PATH ?? "/usr/bin:/bin",
			XDG_CACHE_HOME: path.join(verificationRoot, "cache"),
			XDG_CONFIG_HOME: path.join(verificationRoot, "xdg-config"),
			XDG_DATA_HOME: path.join(verificationRoot, "data"),
		};
		const result = runVersion(source, ["--version"], {
			cwd: verificationRoot,
			encoding: "utf8",
			env: environment,
			maxBuffer: 64 * 1024,
			shell: false,
			timeout: 15_000,
		});
		if (
			result.error ||
			result.status !== 0 ||
			result.signal !== null ||
			result.stderr !== "" ||
			result.stdout.trim() !== `${claudeCodeVersion} (Claude Code)`
		) {
			throw runtimeError("source_version_mismatch");
		}
	} finally {
		safeRemoveStaging(verificationRoot);
	}
}

export function claudeRuntimeTarget({ architecture = process.arch, platform = process.platform } = {}) {
	if (["darwin", "win32"].includes(platform) && ["arm64", "x64"].includes(architecture)) {
		return `${platform}-${architecture}`;
	}
	if (platform === "linux" && ["arm64", "x64"].includes(architecture)) {
		const usesGlibc = Boolean(process.report?.getReport?.()?.header?.glibcVersionRuntime);
		return `linux-${architecture}-${usesGlibc ? "gnu" : "musl"}`;
	}
	throw runtimeError("target_unsupported");
}

export async function resolveClaudeRuntimeArtifact(configuration) {
	configuration = exactKeys(
		configuration,
		["claudeCodeVersion", "runtimeRoot", "sdkVersion", "target"],
		"configuration_invalid",
	);
	const normalized = Object.freeze({
		claudeCodeVersion: exactVersion(
			configuration.claudeCodeVersion,
			"claude_code_version_invalid",
		),
		runtimeRoot: absolutePath(configuration.runtimeRoot, "root_invalid"),
		sdkVersion: exactVersion(configuration.sdkVersion, "sdk_version_invalid"),
		target: exactTarget(configuration.target),
	});
	return capability(await loadDescriptor(normalized));
}

/** The folder that holds this version's program and its manifest, and nothing else. */
export function claudeRuntimeFolder(configuration) {
	return tuplePaths(configuration).tupleDirectory;
}

export function claudeRuntimeArtifactDescriptor(artifact) {
	const descriptor = capabilities.get(artifact);
	if (!descriptor) throw runtimeError("capability_invalid");
	return descriptor;
}

/** Whether the program's file is untouched since it was hashed for `artifact`. A
 * touched one can still be the same program: only hashing it again tells. */
export function isClaudeRuntimeArtifactUntouched(artifact) {
	const { executableIdentity, executablePath } = claudeRuntimeArtifactDescriptor(artifact);
	try {
		const metadata = executableMetadata(fs.lstatSync(executablePath, { bigint: true }), {
			managed: true,
			reason: "executable_replaced",
		});
		return sameFileIdentity(
			fileIdentity(metadata, executableIdentity.sha256),
			executableIdentity,
		);
	} catch {
		return false;
	}
}

export function attestClaudeRuntimeArtifact(artifact) {
	if (!isClaudeRuntimeArtifactUntouched(artifact)) throw runtimeError("executable_replaced");
	return claudeRuntimeArtifactDescriptor(artifact);
}

/** Whether some version of the runtime is installed under `runtimeRoot`. */
export function hasClaudeRuntimeArtifact(runtimeRoot) {
	const inside = (directory, prefix) => {
		try {
			return fs
				.readdirSync(directory)
				.filter((name) => name.startsWith(prefix))
				.map((name) => path.join(directory, name));
		} catch {
			return [];
		}
	};
	return inside(runtimeRoot, "sdk-")
		.flatMap((sdk) => inside(sdk, "cli-"))
		.flatMap((version) => inside(version, `${process.platform}-`))
		.some((installed) => fs.existsSync(path.join(installed, MANIFEST_FILE)));
}

/** Installs `sourceExecutable` for its version tuple. With `moveSource`, a file
 * of this account's on the runtime root's own file system is moved into place,
 * so a second copy never takes room; otherwise the source stays as it is. */
export async function installClaudeRuntimeArtifact(
	configuration,
	{ platform = process.platform, runVersion = spawnSync } = {},
) {
	const configurationKeys = [
		"claudeCodeVersion",
		"runtimeRoot",
		"sdkVersion",
		"sourceExecutable",
		"target",
	];
	if (configuration?.sourceSha256 !== undefined) {
		configurationKeys.push("sourceSha256");
	}
	if (configuration?.moveSource !== undefined) {
		configurationKeys.push("moveSource");
	}
	configuration = exactKeys(
		configuration,
		configurationKeys,
		"configuration_invalid",
	);
	const normalized = Object.freeze({
		claudeCodeVersion: exactVersion(
			configuration.claudeCodeVersion,
			"claude_code_version_invalid",
		),
		runtimeRoot: absolutePath(configuration.runtimeRoot, "root_invalid"),
		sdkVersion: exactVersion(configuration.sdkVersion, "sdk_version_invalid"),
		target: exactTarget(configuration.target),
	});
	const sourcePath = absolutePath(configuration.sourceExecutable, "source_invalid");
	let source;
	try {
		source = process.platform === "win32" ? sourcePath : fs.realpathSync(sourcePath);
	} catch {
		throw runtimeError("source_invalid");
	}
	const paths = tuplePaths(normalized);
	fs.mkdirSync(paths.runtimeRoot, { mode: 0o700, recursive: true });
	ownerDirectory(paths.runtimeRoot, "root_unsafe");
	const sourceBefore = await hashExecutable(source, {
		managed: false,
		reason: "source_unsafe",
	});
	if (
		configuration.sourceSha256 !== undefined &&
		(!DIGEST_PATTERN.test(configuration.sourceSha256) ||
			sourceBefore.sha256 !== configuration.sourceSha256)
	) {
		throw runtimeError("source_digest_mismatch");
	}
	exactVersionOutput(source, normalized.claudeCodeVersion, paths.runtimeRoot, runVersion);
	const sourceAfter = await hashExecutable(source, {
		managed: false,
		reason: "source_replaced",
	});
	if (!sameFileIdentity(sourceBefore, sourceAfter)) throw runtimeError("source_replaced");

	ensureOwnerDirectory(paths.sdkDirectory, "sdk_directory_unsafe");
	ensureOwnerDirectory(paths.versionDirectory, "version_directory_unsafe");
	try {
		ownerDirectory(paths.tupleDirectory, "tuple_directory_unsafe", "artifact_unavailable");
		return resolveClaudeRuntimeArtifact(normalized);
	} catch (error) {
		if (error?.reason !== "artifact_unavailable") throw error;
	}

	const staging = path.join(
		paths.versionDirectory,
		`.${normalized.target}.${process.pid}.${randomBytes(8).toString("hex")}.stage`,
	);
	ensureOwnerDirectory(staging, "staging_directory_unsafe");
	try {
		const executable = executableFile(normalized.target);
		const stagedExecutable = path.join(staging, executable);
		if (configuration.moveSource === true) {
			await renameRuntimePath(source, stagedExecutable, { platform });
		} else {
			fs.copyFileSync(source, stagedExecutable, fs.constants.COPYFILE_EXCL);
		}
		setPrivateMode(stagedExecutable, 0o500);
		const stagedIdentity = await hashExecutable(stagedExecutable, {
			managed: true,
			reason: "staged_executable_unsafe",
		});
		if (stagedIdentity.sha256 !== sourceBefore.sha256) {
			throw runtimeError("staged_executable_digest_mismatch");
		}
		const manifest = {
			claudeCodeVersion: normalized.claudeCodeVersion,
			executable,
			executableSha256: stagedIdentity.sha256,
			schema: ARTIFACT_SCHEMA,
			sdkVersion: normalized.sdkVersion,
			target: normalized.target,
		};
		const stagedManifest = path.join(staging, MANIFEST_FILE);
		fs.writeFileSync(stagedManifest, `${JSON.stringify(manifest)}\n`, {
			flag: "wx",
			mode: 0o600,
			flush: true,
		});
		syncDirectory(staging);
		await renameRuntimePath(staging, paths.tupleDirectory, { platform, publish: true });
		syncDirectory(paths.versionDirectory);
	} catch (error) {
		if (error?.code === "DURE_CLAUDE_RUNTIME_CONTRACT") throw error;
		throw runtimeError("install_failed", error);
	} finally {
		safeRemoveStaging(staging);
	}
	return resolveClaudeRuntimeArtifact(normalized);
}
