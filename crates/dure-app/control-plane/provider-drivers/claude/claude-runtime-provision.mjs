import fs from "node:fs";
import path from "node:path";
import { pipeline } from "node:stream/promises";

import {
	installClaudeRuntimeArtifact,
	resolveClaudeRuntimeArtifact,
} from "./claude-runtime-artifact.mjs";
import { spawn } from "./program-launch.mjs";

const DOWNLOAD_TIMEOUT_MS = 5 * 60 * 1_000;
const TAR = "/usr/bin/tar";
const REGISTRY = "registry.npmjs.org";
const PROVISION = "DURE_CLAUDE_RUNTIME_PROVISION";
/** What checking the program before it is installed may write beside it. */
const ROOM_MARGIN_BYTES = 16 * 1024 * 1024;
const FULL = new Set(["ENOSPC", "EDQUOT"]);
const STAGING = ".provision-";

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

function tarballUrl(packageName, sdkVersion) {
	const packageLeaf = packageName.slice(packageName.lastIndexOf("/") + 1);
	return `https://${REGISTRY}/${packageName}/-/${packageLeaf}-${sdkVersion}.tgz`;
}

async function requestArchive(url, fetchRequest, stopped) {
	let response;
	try {
		response = await fetchRequest(url, {
			signal: AbortSignal.any([AbortSignal.timeout(DOWNLOAD_TIMEOUT_MS), stopped]),
		});
	} catch (cause) {
		throw downloadFailed(cause);
	}
	if (!response.ok || !response.body) throw downloadFailed();
	return response.body;
}

/** Writes the archive's `entry` to `target` while the archive arrives. The
 * download ends once tar has ended or the program can't be written, also when
 * the network has stalled by then; `stop` tells the request. */
async function unpackExecutable({ archive, entry, executableSize, maximumBytes, stop, target }) {
	let failure;
	/** `chunks` while they are at most `limit` bytes. The first of these to fail
	 * is why the whole failed: what the pipes say after it only follows. */
	async function* atMost(chunks, limit, tooMany, lost) {
		let bytes = 0;
		try {
			for await (const chunk of chunks) {
				bytes += chunk.byteLength;
				if (bytes > limit) throw (failure ??= provisionError(tooMany));
				yield chunk;
			}
		} catch (cause) {
			if (!stop.signal.aborted) failure ??= lost(cause);
			throw cause;
		}
	}
	const child = spawn(TAR, ["-xzOf", "-", entry], {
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
		atMost(archive, maximumBytes, "archive_too_large", downloadFailed),
		child.stdin,
	);
	// Its failure is in `failure`; one that only says that tar ended is none.
	receiving.catch(() => {});
	writing.catch(() => child.kill());
	const [written, exit] = await Promise.allSettled([writing, exited]);
	stop.abort();
	const full = within(written.reason, isFull);
	if (full ?? failure) throw full ?? failure;
	// tar's exit and the program's size and digest decide.
	if (written.status === "rejected" || exit.value !== 0) {
		throw provisionError("extract_failed", { cause: written.reason ?? exit.reason });
	}
	if (fs.statSync(target).size !== executableSize) {
		throw provisionError("source_size_mismatch");
	}
	fs.chmodSync(target, 0o500);
}

/** Removes what a download left that was killed. One that still runs is younger
 * than its own time limit; twice that leaves it time to check the program. */
function removeLeftovers(runtimeRoot) {
	const before = Date.now() - 2 * DOWNLOAD_TIMEOUT_MS;
	for (const entry of fs.readdirSync(runtimeRoot, { withFileTypes: true })) {
		if (!entry.isDirectory() || !entry.name.startsWith(STAGING)) continue;
		const leftover = path.join(runtimeRoot, entry.name);
		try {
			if (fs.lstatSync(leftover).mtimeMs < before) {
				fs.rmSync(leftover, { force: true, recursive: true });
			}
		} catch {
			// Another download may have removed it; otherwise it stays.
		}
	}
}

const INSTALL_WORDS = Object.freeze({
	source_version_mismatch: "Claude's chat runtime was downloaded, but it doesn't run on this host.",
});

/** The pinned runtime of this host, downloaded first where it isn't there yet.
 * An error says why in `reason` and, for the person, in `detail`. */
export async function ensureClaudeRuntimeArtifact(configuration, dependencies = {}) {
	try {
		return await provisionedArtifact(configuration, dependencies);
	} catch (error) {
		if (typeof error?.reason === "string" && Object.isExtensible(error)) {
			error.detail ??=
				INSTALL_WORDS[error.reason] ??
				`Claude's chat runtime could not be installed on this host (${error.reason}).`;
		}
		throw error;
	}
}

async function provisionedArtifact(configuration, dependencies) {
	const tuple = {
		claudeCodeVersion: configuration.claudeCodeVersion,
		runtimeRoot: configuration.runtimeRoot,
		sdkVersion: configuration.sdkVersion,
		target: configuration.runtimeSource.target,
	};
	try {
		return await resolveClaudeRuntimeArtifact(tuple);
	} catch (error) {
		if (error?.reason !== "artifact_unavailable") throw error;
	}

	const { runtimeSource, runtimeRoot, sdkVersion } = configuration;
	const readRoom = dependencies.readRoom ?? claudeRuntimeRoom;
	const room = () => readRoom({ executableSize: runtimeSource.executableSize, runtimeRoot });
	removeLeftovers(runtimeRoot);
	const before = room();
	if (lacksRoom(before)) throw noRoom(before);
	const stop = new AbortController();
	let staging;
	const discard = () => {
		if (staging !== undefined) fs.rmSync(staging, { force: true, recursive: true });
	};
	try {
		staging = fs.mkdtempSync(path.join(runtimeRoot, STAGING));
		fs.chmodSync(staging, 0o700);
		const sourceExecutable = path.join(staging, "claude-source");
		await unpackExecutable({
			archive: await requestArchive(
				tarballUrl(runtimeSource.packageName, sdkVersion),
				dependencies.fetchRequest ?? globalThis.fetch,
				stop.signal,
			),
			entry: `package/${runtimeSource.binary}`,
			executableSize: runtimeSource.executableSize,
			maximumBytes: runtimeSource.executableSize + 1024 * 1024,
			stop,
			target: sourceExecutable,
		});
		return await installClaudeRuntimeArtifact({
			...tuple,
			moveSource: true,
			sourceExecutable,
			sourceSha256: runtimeSource.executableSha256,
		});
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
