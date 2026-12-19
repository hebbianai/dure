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

const megabytes = (bytes) => Math.ceil(bytes / (1024 * 1024));

/** `detail` is one line for the person whose chat could not start. */
function provisionError(reason, { cause, detail } = {}) {
	const error = new Error(`dure_claude_runtime_provision_${reason}`, { cause });
	error.code = PROVISION;
	error.eligibility = "chat_ineligible";
	error.reason = reason;
	error.detail =
		detail ?? `Claude's chat runtime could not be installed on this host (${reason}).`;
	return error;
}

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

async function requestArchive(url, fetchRequest) {
	let response;
	try {
		response = await fetchRequest(url, {
			signal: AbortSignal.timeout(DOWNLOAD_TIMEOUT_MS),
		});
	} catch (cause) {
		throw downloadFailed(cause);
	}
	if (!response.ok || !response.body) throw downloadFailed();
	return response.body;
}

async function* atMost(chunks, maximumBytes, lost, tooMany) {
	let bytes = 0;
	try {
		for await (const chunk of chunks) {
			bytes += chunk.byteLength;
			if (bytes > maximumBytes) throw provisionError(tooMany);
			yield chunk;
		}
	} catch (cause) {
		throw cause?.code === PROVISION ? cause : lost(cause);
	}
}

/** Writes the archive's `entry` to `target` while the archive arrives. */
async function unpackExecutable({ archive, entry, executableSize, maximumBytes, target }) {
	const child = spawn(TAR, ["-xzOf", "-", entry], {
		shell: false,
		stdio: ["pipe", "pipe", "ignore"],
	});
	const exited = new Promise((resolve, reject) => {
		child.once("error", reject);
		child.once("close", (code) => resolve(code));
	});
	const writing = pipeline(
		atMost(child.stdout, executableSize, (cause) => cause, "source_size_mismatch"),
		fs.createWriteStream(target, { flags: "wx", mode: 0o600 }),
	);
	writing.catch(() => child.kill());
	const [received, written, exit] = await Promise.allSettled([
		pipeline(
			atMost(archive, maximumBytes, downloadFailed, "archive_too_large"),
			child.stdin,
		),
		writing,
		exited,
	]);
	if (FULL.has(written.reason?.code)) throw written.reason;
	for (const { reason } of [received, written]) {
		if (reason?.code === PROVISION) throw reason;
	}
	// What the pipe to tar says is not a cause: tar may stop reading once it
	// has the entry. Its exit and the program's size and digest decide.
	if (written.status === "rejected" || exit.value !== 0) {
		throw provisionError("extract_failed", { cause: written.reason ?? exit.reason });
	}
	if (fs.statSync(target).size !== executableSize) {
		throw provisionError("source_size_mismatch");
	}
	fs.chmodSync(target, 0o500);
}

export async function ensureClaudeRuntimeArtifact(configuration, dependencies = {}) {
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
	const before = room();
	if (lacksRoom(before)) throw noRoom(before);
	let staging;
	const discard = () => {
		if (staging !== undefined) fs.rmSync(staging, { force: true, recursive: true });
	};
	try {
		staging = fs.mkdtempSync(path.join(runtimeRoot, ".provision-"));
		fs.chmodSync(staging, 0o700);
		const sourceExecutable = path.join(staging, "claude-source");
		await unpackExecutable({
			archive: await requestArchive(
				tarballUrl(runtimeSource.packageName, sdkVersion),
				dependencies.fetchRequest ?? globalThis.fetch,
			),
			entry: `package/${runtimeSource.binary}`,
			executableSize: runtimeSource.executableSize,
			maximumBytes: runtimeSource.executableSize + 1024 * 1024,
			target: sourceExecutable,
		});
		return await installClaudeRuntimeArtifact({
			...tuple,
			moveSource: true,
			sourceExecutable,
			sourceSha256: runtimeSource.executableSha256,
		});
	} catch (error) {
		if (!FULL.has(error?.code)) throw error;
		// What this attempt wrote isn't what keeps the home full.
		discard();
		throw noRoom(room(), error);
	} finally {
		discard();
	}
}
