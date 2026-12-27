import fs from "node:fs";
import path from "node:path";
import { pipeline } from "node:stream/promises";

import {
	claudeRuntimeFolder,
	installClaudeRuntimeArtifact,
	resolveClaudeRuntimeArtifact,
	safeRemoveStaging,
} from "./claude-runtime-artifact.mjs";
import { ownedDirectory, setPrivateMode, spawn } from "./program-launch.mjs";

/** A download ends when nothing has arrived for this long, or after the limit: a
 * slow line gets the program too, as the first Claude chat waits for it. */
const STALLED_MS = 60 * 1_000;
const DOWNLOAD_LIMIT_MS = 30 * 60 * 1_000;
const REGISTRY = "registry.npmjs.org";
const PROVISION = "DURE_CLAUDE_RUNTIME_PROVISION";
/** What checking the program before it is installed may write beside it. */
const ROOM_MARGIN_BYTES = 16 * 1024 * 1024;
const FULL = new Set(["ENOSPC", "EDQUOT"]);
/** A download's folder, named with the process that makes it. */
const stagingPrefix = () => `.provision-${process.pid}-`;
/** What a download, the check of its program and its installation work in. */
const STAGING =
	/^\.(?:provision-(\d{1,10})-[A-Za-z0-9]{6}|verify-(\d{1,10})-[0-9a-f]{16}|[a-z0-9-]+\.(\d{1,10})\.[0-9a-f]{16}\.stage)$/u;

const megabytes = (bytes) => Math.ceil(bytes / (1024 * 1024));

/** `detail` is one line for the person whose chat could not start. */
function provisionError(reason, { cause, detail } = {}) {
	const error = new Error(`dure_claude_runtime_provision_${reason}`, { cause });
	error.code = PROVISION;
	error.eligibility = "chat_ineligible";
	error.reason = reason;
	if (detail !== undefined) error.detail = detail;
	return error;
}

/** The first error for which `is` holds: `error` itself, one that a pipeline
 * gathered in it, or what caused it. */
function within(error, is) {
	if (!error || is(error)) return error || undefined;
	for (const inner of [...(error.errors ?? []), error.cause]) {
		const found = within(inner, is);
		if (found) return found;
	}
	return undefined;
}

const isFull = (error) => FULL.has(error.code);

const downloadFailed = (cause) =>
	provisionError("download_failed", {
		cause,
		detail: `Claude's chat runtime could not be downloaded from ${REGISTRY}.`,
	});

/** The room the runtime takes under `runtimeRoot`, and what this account still
 * has there (null when the file system doesn't say), in bytes. Only the program
 * is ever written: its archive is unpacked as it arrives. */
export function claudeRuntimeRoom({ executableSize, runtimeRoot }) {
	const neededBytes = executableSize + ROOM_MARGIN_BYTES;
	let at = runtimeRoot;
	while (!fs.existsSync(at) && path.dirname(at) !== at) at = path.dirname(at);
	try {
		const { bavail, bsize } = fs.statfsSync(at);
		return { freeBytes: bavail * bsize, neededBytes };
	} catch {
		return { freeBytes: null, neededBytes };
	}
}

/** Whether `room` is known to be too little. */
export const lacksRoom = ({ freeBytes, neededBytes }) =>
	freeBytes !== null && freeBytes < neededBytes;

function noRoom(room, cause) {
	// A quota can be full while the file system still has room.
	const free = lacksRoom(room) ? `${megabytes(room.freeBytes)} MB is free` : "it is full";
	return provisionError("no_room", {
		cause,
		detail: `Claude's chat runtime needs ${megabytes(room.neededBytes)} MB in this host's home, and ${free}.`,
	});
}

function tarUnavailable(cause) {
	return provisionError("tar_unavailable", {
		cause,
		detail: "Claude's chat runtime needs Windows tar.exe in %SystemRoot%\\System32. Check SystemRoot and that tar.exe is installed there.",
	});
}

export function tarProgram(platform = process.platform, systemRoot = process.env.SystemRoot) {
	if (platform !== "win32") return "/usr/bin/tar";
	if (typeof systemRoot !== "string" ||
		!/^[A-Za-z]:\\[^<>:"/|?*\u0000-\u001f]+$/u.test(systemRoot) ||
		path.win32.normalize(systemRoot) !== systemRoot) {
		throw tarUnavailable();
	}
	return path.win32.join(systemRoot, "System32", "tar.exe");
}

function tarballUrl(packageName, sdkVersion) {
	const packageLeaf = packageName.slice(packageName.lastIndexOf("/") + 1);
	return `https://${REGISTRY}/${packageName}/-/${packageLeaf}-${sdkVersion}.tgz`;
}

/** Aborts `stop` once `arrived` has not been called for `stalledMs`. */
function watchArrivals(stop, stalledMs) {
	let timer;
	const arrived = () => {
		clearTimeout(timer);
		if (!stop.signal.aborted) timer = setTimeout(() => stop.abort(), stalledMs);
	};
	stop.signal.addEventListener("abort", () => clearTimeout(timer), { once: true });
	arrived();
	return arrived;
}

async function requestArchive(url, fetchRequest, stopped) {
	let response;
	try {
		response = await fetchRequest(url, { signal: stopped });
	} catch (cause) {
		throw downloadFailed(cause);
	}
	if (!response.ok || !response.body) throw downloadFailed();
	return response.body;
}

/** Writes the archive's `entry` to `target` while the archive arrives. The
 * download ends once tar has ended or the program can't be written, also when
 * the network has stalled by then, and once `stopped` is aborted. */
async function unpackExecutable({
	archive,
	arrived,
	entry,
	executableSize,
	maximumBytes,
	stopped,
	target,
}, { platform = process.platform, spawnTar = spawn, systemRoot }) {
	let failure;
	/** `chunks` while they are at most `limit` bytes. The first failure is why the
	 * whole failed: what the pipes say after it only follows. */
	async function* atMost(chunks, limit, tooMany, lost, onChunk = () => {}) {
		let bytes = 0;
		try {
			for await (const chunk of chunks) {
				onChunk();
				bytes += chunk.byteLength;
				if (bytes > limit) throw (failure ??= provisionError(tooMany));
				yield chunk;
			}
		} catch (cause) {
			failure ??= lost(cause);
			throw cause;
		}
	}
	const child = spawnTar(tarProgram(platform, systemRoot), ["-xzOf", "-", entry], {
		shell: false,
		stdio: ["pipe", "pipe", "ignore"],
	});
	const exited = new Promise((resolve, reject) => {
		child.once("error", reject);
		child.once("close", (code) => resolve(code));
	});
	const writing = pipeline(
		atMost(child.stdout, executableSize, "source_size_mismatch", () => undefined),
		fs.createWriteStream(target, { flags: "wx", mode: 0o600 }),
	);
	const receiving = pipeline(
		atMost(archive, maximumBytes, "archive_too_large", downloadFailed, arrived),
		child.stdin,
	);
	const end = () => {
		failure ??= downloadFailed(stopped.reason);
		child.stdin.destroy();
	};
	if (stopped.aborted) end();
	else stopped.addEventListener("abort", end, { once: true });
	// Its failure is in `failure`; one that only says that tar ended is none.
	receiving.catch(() => {});
	writing.catch(() => child.kill());
	const [written, exit] = await Promise.allSettled([writing, exited]);
	stopped.removeEventListener("abort", end);
	if (platform === "win32" && exit.reason?.code === "ENOENT") {
		throw tarUnavailable(exit.reason);
	}
	const full = within(written.reason, isFull);
	if (full ?? failure) throw full ?? failure;
	// tar's exit and the program's size and digest decide.
	if (written.status === "rejected" || exit.value !== 0) {
		throw provisionError("extract_failed", { cause: written.reason ?? exit.reason });
	}
	if (fs.statSync(target).size !== executableSize) {
		throw provisionError("source_size_mismatch");
	}
	setPrivateMode(target, 0o500);
}

/** Whether process `pid` still runs, or may. */
function mayRun(pid) {
	try {
		process.kill(pid, 0);
		return true;
	} catch (error) {
		return error?.code !== "ESRCH";
	}
}

/** Removes what downloads left whose process is gone: only folders of this
 * account with a download's own name, which says whose it was. Two containers
 * can share a home and not see each other's processes, so a young one stays
 * too. Whatever goes wrong here never stops the new download. */
function removeLeftovers(directory) {
	const before = Date.now() - 2 * DOWNLOAD_LIMIT_MS;
	let names = [];
	try {
		names = fs.readdirSync(directory);
	} catch {
		// Making this download's own folder shows what is wrong.
	}
	for (const name of names) {
		const owner = STAGING.exec(name)?.slice(1).find(Boolean);
		if (owner === undefined) continue;
		const leftover = path.join(directory, name);
		try {
			const stat = fs.lstatSync(leftover);
			if (!ownedDirectory(stat)) continue;
			if (stat.mtimeMs >= before || mayRun(Number(owner))) continue;
			safeRemoveStaging(leftover);
		} catch {
			// It stays, and the next download tries again.
		}
	}
}

/** An installed program that isn't the one its manifest names stays where it is
 * and is never run. Without its folder, the next chat downloads it again. */
const changedProgram = (tuple) =>
	`Claude's program was changed after Dure installed it, so Dure doesn't run it. Delete the folder ${claudeRuntimeFolder(tuple)} on this host and start the chat again: Dure then downloads the program again.`;

const INSTALL_WORDS = Object.freeze({
	executable_digest_mismatch: changedProgram,
	source_version_mismatch: () =>
		"Claude's chat runtime was downloaded, but it doesn't run on this host.",
});

/** The pinned runtime of this host, downloaded first where it isn't there yet.
 * An error says why in `reason` and, for the person, in `detail`. */
export async function ensureClaudeRuntimeArtifact(configuration, dependencies = {}) {
	const tuple = {
		claudeCodeVersion: configuration.claudeCodeVersion,
		runtimeRoot: configuration.runtimeRoot,
		sdkVersion: configuration.sdkVersion,
		target: configuration.runtimeSource.target,
	};
	try {
		return await provisionedArtifact(tuple, configuration.runtimeSource, dependencies);
	} catch (error) {
		if (typeof error?.reason === "string" && Object.isExtensible(error)) {
			error.detail ??=
				INSTALL_WORDS[error.reason]?.(tuple) ??
				`Claude's chat runtime could not be installed on this host (${error.reason}).`;
		}
		throw error;
	}
}

async function provisionedArtifact(tuple, runtimeSource, dependencies) {
	try {
		return await resolveClaudeRuntimeArtifact(tuple);
	} catch (error) {
		if (error?.reason !== "artifact_unavailable") throw error;
	}

	const { runtimeRoot, sdkVersion } = tuple;
	const readRoom = dependencies.readRoom ?? claudeRuntimeRoom;
	const room = () => readRoom({ executableSize: runtimeSource.executableSize, runtimeRoot });
	removeLeftovers(runtimeRoot);
	removeLeftovers(path.dirname(claudeRuntimeFolder(tuple)));
	const before = room();
	if (lacksRoom(before)) throw noRoom(before);
	const stop = new AbortController();
	const stopped = AbortSignal.any([AbortSignal.timeout(DOWNLOAD_LIMIT_MS), stop.signal]);
	const arrived = watchArrivals(stop, dependencies.stalledMs ?? STALLED_MS);
	let staging;
	const discard = () => {
		if (staging !== undefined) safeRemoveStaging(staging);
	};
	try {
		staging = fs.mkdtempSync(path.join(runtimeRoot, stagingPrefix()));
		setPrivateMode(staging, 0o700);
		const sourceExecutable = path.join(
			staging,
			process.platform === "win32" ? "claude-source.exe" : "claude-source",
		);
		await unpackExecutable({
			archive: await requestArchive(
				tarballUrl(runtimeSource.packageName, sdkVersion),
				dependencies.fetchRequest ?? globalThis.fetch,
				stopped,
			),
			arrived,
			entry: `package/${runtimeSource.binary}`,
			executableSize: runtimeSource.executableSize,
			maximumBytes: runtimeSource.executableSize + 1024 * 1024,
			stopped,
			target: sourceExecutable,
		}, dependencies);
		return await installClaudeRuntimeArtifact({
			...tuple,
			moveSource: true,
			sourceExecutable,
			sourceSha256: runtimeSource.executableSha256,
		}, dependencies);
	} catch (error) {
		if (!within(error, isFull)) throw error;
		// What this attempt wrote isn't what keeps the home full.
		discard();
		throw noRoom(room(), error);
	} finally {
		stop.abort();
		discard();
	}
}
