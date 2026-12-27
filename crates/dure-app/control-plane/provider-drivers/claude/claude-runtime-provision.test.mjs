import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { Writable } from "node:stream";
import test from "node:test";

import { binary, provisionFixture, windows } from "../../tests/fixtures/claude-host-test.mjs";
import { setPrivateMode, spawn } from "./program-launch.mjs";
import {
	claudeRuntimeArtifactDescriptor,
	claudeRuntimeTarget,
} from "./claude-runtime-artifact.mjs";
import { claudeRuntimeRoom, tarProgram } from "./claude-runtime-provision.mjs";

const TARGET = claudeRuntimeTarget();

/** Runs `body` with a runtime root and the packed runtime, then removes both. */
async function withFixture(body) {
	const made = fixture();
	try {
		await body(made);
	} finally {
		fs.rmSync(made.root, { force: true, recursive: true });
	}
}

/** The npm archive of `entries` under `root`'s source folder. */
function packed(root, entries) {
	const archive = path.join(root, "runtime.tgz");
	const result = spawnSync(
		tarProgram(),
		["-czf", archive, "-C", path.join(root, "source"), ...entries],
		{ encoding: "utf8", shell: false },
	);
	assert.equal(result.error, undefined);
	assert.equal(result.status, 0, result.stderr);
	return fs.readFileSync(archive);
}

function fixture() {
	const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-claude-provision-test-"));
	setPrivateMode(root, 0o700);
	const runtimeRoot = path.join(root, "managed");
	fs.mkdirSync(runtimeRoot, { mode: 0o700 });
	const sourceRoot = path.join(root, "source");
	const packageRoot = path.join(sourceRoot, "package");
	fs.mkdirSync(packageRoot, { mode: 0o700, recursive: true });
	const executable = path.join(packageRoot, binary);
	fs.writeFileSync(
		executable,
		'#!/usr/bin/env node\nif (process.argv[2] === "--version") process.stdout.write("2.1.234 (Claude Code)\\n");\n',
		{ flag: "wx", mode: 0o700 },
	);
	return {
		archive: packed(root, [`package/${binary}`]),
		configuration: {
			claudeCodeVersion: "2.1.234",
			runtimeRoot,
			runtimeSource: {
				binary,
				executableSha256: `sha256:${createHash("sha256")
					.update(fs.readFileSync(executable))
					.digest("hex")}`,
				executableSize: fs.statSync(executable).size,
				packageName: `@anthropic-ai/claude-agent-sdk-${TARGET.replace(/-gnu$/u, "")}`,
				target: TARGET,
			},
			sdkVersion: "0.3.234",
		},
		root,
	};
}

test("Windows unpacking uses only the system tar under an absolute SystemRoot", () => {
	assert.equal(tarProgram("win32", "D:\\Windows"), "D:\\Windows\\System32\\tar.exe");
	assert.equal(tarProgram("linux"), "/usr/bin/tar");
	for (const root of [null, "", "Windows", "C:Windows", "\\Windows", "C:\\..\\other", "\\\\remote\\share"]) {
		assert.throws(() => tarProgram("win32", root),
			(error) => error.reason === "tar_unavailable" && error.detail.includes("tar.exe"));
	}
});

test("a missing Windows tar.exe reports the system location and leaves no download", () =>
	withFixture(async ({ archive, configuration, root }) => {
		// Use a real missing executable. Outside Windows map the drive to
		// the empty fixture folder so the local OS can attempt the spawn.
		const systemRoot = windows ? root : "C:\\Windows";
		await assert.rejects(provisionFixture(configuration, {
			fetchRequest: async () => new Response(archive),
			platform: "win32",
			systemRoot,
			spawnTar(program, args, options) {
				assert.equal(program, path.win32.join(systemRoot, "System32", "tar.exe"));
				return spawn(windows ? program : path.join(root, "System32", "tar.exe"), args, options);
			},
		}), (error) => error.reason === "tar_unavailable" && error.cause?.code === "ENOENT" &&
			error.detail.includes("%SystemRoot%\\System32") && error.detail.includes("tar.exe"));
		assert.deepEqual(fs.readdirSync(configuration.runtimeRoot), []);
	}));

test("busy verification, staging and download folders cannot mask an install result", (t) =>
	withFixture(async ({ archive, configuration, root }) => {
		const attempts = [];
		const remove = fs.rmSync;
		t.mock.method(fs, "rmSync", (target, options) => {
			if (target === root) return remove(target, options);
			attempts.push({ name: path.basename(target), options });
			throw Object.assign(new Error("busy"), { code: "EBUSY" });
		});
		const dependencies = { fetchRequest: async () => new Response(archive) };
		const rename = fs.renameSync;
		const blocked = t.mock.method(fs, "renameSync", (from, to) => {
			if (!from.endsWith(".stage")) return rename(from, to);
			throw Object.assign(new Error("publish failed"), { code: "EIO" });
		});
		await assert.rejects(provisionFixture(configuration, dependencies),
			(error) => error.reason === "install_failed" && error.cause?.code === "EIO");
		blocked.mock.restore();
		const artifact = await provisionFixture(configuration, dependencies);
		assert.ok(fs.existsSync(artifact.executablePath));
		assert.ok(attempts.some(({ name }) => name.startsWith(".verify-")));
		assert.ok(attempts.some(({ name }) => name.endsWith(".stage")));
		assert.ok(attempts.some(({ name }) => name.startsWith(".provision-")));
		for (const { options } of attempts) {
			assert.ok(options.maxRetries > 0 && options.retryDelay > 0);
		}
	}));

test("a missing SDK-pinned Claude runtime is materialized once and then reused", async () => {
	const { archive, configuration, root } = fixture();
	let fetches = 0;
	try {
		const artifact = await provisionFixture(configuration, {
			async fetchRequest(url) {
				fetches += 1;
				assert.equal(
					url,
					`https://registry.npmjs.org/${configuration.runtimeSource.packageName}/-/claude-agent-sdk-${TARGET.replace(/-gnu$/u, "")}-0.3.234.tgz`,
				);
				return new Response(archive, { status: 200 });
			},
		});
		assert.equal(fetches, 1);
		assert.equal(
			claudeRuntimeArtifactDescriptor(artifact).executableIdentity.sha256,
			configuration.runtimeSource.executableSha256,
		);

		const reused = await provisionFixture(configuration, {
			fetchRequest() {
				throw new Error("an installed tuple must not download again");
			},
		});
		assert.equal(
			claudeRuntimeArtifactDescriptor(reused).executablePath,
			claudeRuntimeArtifactDescriptor(artifact).executablePath,
		);
		assert.equal(fetches, 1);
	} finally {
		fs.rmSync(root, { force: true, recursive: true });
	}
});

test("the program is moved into place, and nothing else stays", (t) =>
	withFixture(async ({ archive, configuration }) => {
		t.mock.method(fs, "copyFileSync", () => assert.fail("a second copy takes its own room"));
		const artifact = await provisionFixture(configuration, {
			fetchRequest: async () => new Response(archive, { status: 200 }),
		});

		const { executablePath } = claudeRuntimeArtifactDescriptor(artifact);
		assert.deepEqual(
			fs.readdirSync(configuration.runtimeRoot, { recursive: true }).sort(),
			[
				"sdk-0.3.234",
				"sdk-0.3.234/cli-2.1.234",
				`sdk-0.3.234/cli-2.1.234/${TARGET}`,
				`sdk-0.3.234/cli-2.1.234/${TARGET}/${binary}`,
				`sdk-0.3.234/cli-2.1.234/${TARGET}/manifest.json`,
			].map((name) => path.normalize(name)),
		);
		if (windows) fs.accessSync(executablePath, fs.constants.W_OK);
		else assert.equal(fs.statSync(executablePath).mode & 0o777, 0o500);
	}));

const MB = 1024 * 1024;

test("a home without room for the program is said so before anything is requested", () =>
	withFixture(async ({ configuration }) => {
		await assert.rejects(
			provisionFixture(configuration, {
				fetchRequest: () => assert.fail("nothing may be downloaded"),
				readRoom: () => ({ freeBytes: 120 * MB, neededBytes: 308 * MB }),
			}),
			(error) =>
				error.reason === "no_room" &&
				error.detail ===
					"Claude's chat runtime needs 308 MB in this host's home, and 120 MB is free.",
		);
		assert.deepEqual(fs.readdirSync(configuration.runtimeRoot), []);
	}));

/** Writing the program fails as on a full disk, half of it already there. */
function fullDisk(t) {
	const full = () => Object.assign(new Error("no space left on device"), { code: "ENOSPC" });
	return t.mock.method(fs, "createWriteStream", (target) => {
		fs.writeFileSync(target, "half of it");
		return new Writable({ write: (_chunk, _encoding, done) => done(full()) });
	}).mock;
}

for (const [what, freeMB, words] of [
	["a home that fills up meanwhile", 120, "120 MB is free"],
	["a full quota on a file system with room", 9000, "it is full"],
]) {
	test(`${what} is said so, by what is free without this attempt`, (t) =>
		withFixture(async ({ archive, configuration }) => {
			const writes = fullDisk(t);
			const rooms = [];
			await assert.rejects(
				provisionFixture(configuration, {
					fetchRequest: async () => new Response(archive, { status: 200 }),
					readRoom() {
						rooms.push(fs.readdirSync(configuration.runtimeRoot).length);
						const freeBytes = (rooms.length === 1 ? 9000 : freeMB) * MB;
						return { freeBytes, neededBytes: 308 * MB };
					},
				}),
				(error) =>
					error.reason === "no_room" &&
					error.detail === `Claude's chat runtime needs 308 MB in this host's home, and ${words}.`,
			);
			assert.equal(writes.callCount(), 1);
			assert.deepEqual(rooms, [0, 0]);
		}));
}

test("a full disk ends the download at once, also when the network stalls", { timeout: 10_000 }, (t) =>
	withFixture(async ({ configuration, root }) => {
		fullDisk(t);
		withJunk(root);
		// The program is all there, and the network stalls in what follows it.
		const archive = packed(root, [`package/${binary}`, "package/junk"]).subarray(0, 512 * 1024);
		let signal;
		let sent = false;
		await assert.rejects(
			provisionFixture(configuration, {
				async fetchRequest(_url, init) {
					signal = init.signal;
					return streamed((controller) => {
						if (sent) return new Promise(() => {});
						controller.enqueue(new Uint8Array(archive));
						sent = true;
					});
				},
			}),
			(error) => error.reason === "no_room",
		);
		assert.equal(signal.aborted, true);
	}));

test("a line that stays silent ends the download, and a slow one doesn't", { timeout: 10_000 }, () =>
	withFixture(async ({ archive, configuration }) => {
		const pieces = (last) => {
			let sent = 0;
			return streamed(async (controller) => {
				if (sent === 8) return last(controller);
				await new Promise((resolve) => setTimeout(resolve, 100));
				const size = Math.ceil(archive.length / 8);
				controller.enqueue(new Uint8Array(archive.subarray(sent * size, (sent + 1) * size)));
				sent += 1;
			});
		};
		const unanswered = (_url, { signal }) =>
			new Promise((_resolve, reject) => {
				signal.addEventListener("abort", () => reject(signal.reason));
			});
		const hangs = async () => pieces(() => new Promise(() => {}));
		for (const fetchRequest of [unanswered, hangs]) {
			await assert.rejects(
				provisionFixture(configuration, { fetchRequest, stalledMs: 400 }),
				(error) => error.reason === "download_failed",
			);
			assert.deepEqual(fs.readdirSync(configuration.runtimeRoot), []);
		}

		// Twice as long as the limit for silence, but something keeps arriving.
		await provisionFixture(configuration, {
			fetchRequest: async () => pieces((controller) => controller.close()),
			stalledMs: 400,
		});
	}));

test("a disk that fills up while the program is installed says so too", (t) =>
	withFixture(async ({ archive, configuration }) => {
		const write = fs.writeFileSync;
		t.mock.method(fs, "writeFileSync", (target, ...rest) => {
			if (!String(target).endsWith("manifest.json")) return write(target, ...rest);
			throw Object.assign(new Error("no space left on device"), { code: "ENOSPC" });
		});
		await assert.rejects(
			provisionFixture(configuration, {
				fetchRequest: async () => new Response(archive, { status: 200 }),
			}),
			(error) => error.reason === "no_room" && error.detail.includes("in this host's home"),
		);
	}));

test("a program that doesn't run here is said so", () =>
	withFixture(async ({ archive, configuration }) => {
		configuration.claudeCodeVersion = "2.1.235";
		await assert.rejects(
			provisionFixture(configuration, {
				fetchRequest: async () => new Response(archive, { status: 200 }),
			}),
			(error) =>
				error.reason === "source_version_mismatch" &&
				error.detail === "Claude's chat runtime was downloaded, but it doesn't run on this host.",
		);
	}));

test("a program of the right size with other contents is refused", () =>
	withFixture(async ({ configuration, root }) => {
		const program = path.join(root, "source", "package", binary);
		const source = fs.readFileSync(program, "utf8");
		fs.writeFileSync(program, source.replace("--version", "--Version"));
		await assert.rejects(
			provisionFixture(configuration, {
				fetchRequest: async () => new Response(packed(root, [`package/${binary}`]), { status: 200 }),
			}),
			(error) =>
				error.reason === "source_digest_mismatch" &&
				error.detail ===
					"Claude's chat runtime could not be installed on this host (source_digest_mismatch).",
		);
		assert.deepEqual(fs.readdirSync(configuration.runtimeRoot), []);
	}));

/** The number of a process that has ended. */
const endedProcess = () => spawnSync(process.execPath, ["--version"]).pid;

test("what a killed download left goes, and nothing else does", () =>
	withFixture(async ({ archive, configuration, root }) => {
		const { runtimeRoot } = configuration;
		const gone = endedProcess();
		const folder = (at, name, { age = 61 } = {}) => {
			const made = path.join(at, name);
			fs.mkdirSync(made, { mode: 0o700 });
			fs.writeFileSync(path.join(made, "claude-source"), "half of it");
			const when = new Date(Date.now() - age * 60 * 1000);
			fs.utimesSync(made, when, when);
		};
		const stays = [
			`.provision-${process.pid}-owners`, // its process still runs, however long the computer slept
			".provision-unowned", // an earlier release's, which doesn't say whose it is
			`.provision-${gone}-toolong7`,
			"something-else",
		];
		const hex = "0123456789abcdef";
		const versions = path.join(runtimeRoot, "sdk-0.3.234", "cli-2.1.234");
		fs.mkdirSync(versions, { mode: 0o700, recursive: true });
		folder(versions, `.${TARGET}.${gone}.${hex}.stage`);
		folder(versions, `.${TARGET}.${process.pid}.${hex}.stage`);
		folder(runtimeRoot, `.verify-${gone}-${hex}`);
		folder(runtimeRoot, `.provision-${gone}-killed`);
		folder(runtimeRoot, `.provision-${gone}-young1`, { age: 59 });
		for (const name of stays) folder(runtimeRoot, name);
		folder(root, "elsewhere");
		const link = path.join(runtimeRoot, `.provision-${gone}-linked`);
		fs.symlinkSync(path.join(root, "elsewhere"), link, windows ? "junction" : "dir");
		const dayAgo = new Date(Date.now() - 24 * 60 * 60 * 1000);
		fs.lutimesSync(link, dayAgo, dayAgo);

		await provisionFixture(configuration, {
			fetchRequest: async () => new Response(archive, { status: 200 }),
		});

		assert.deepEqual(
			fs.readdirSync(runtimeRoot).sort(),
			[...stays, `.provision-${gone}-young1`, `.provision-${gone}-linked`, "sdk-0.3.234"].sort(),
		);
		assert.deepEqual(fs.readdirSync(versions).sort(), [`.${TARGET}.${process.pid}.${hex}.stage`, TARGET].sort());
		assert.deepEqual(fs.readdirSync(path.join(root, "elsewhere")), ["claude-source"]);
	}));

test("a leftover that can't be removed doesn't stop the download", (t) =>
	withFixture(async ({ archive, configuration }) => {
		const leftover = path.join(configuration.runtimeRoot, `.provision-${endedProcess()}-killed`);
		fs.mkdirSync(leftover, { mode: 0o700 });
		const dayAgo = new Date(Date.now() - 24 * 60 * 60 * 1000);
		fs.utimesSync(leftover, dayAgo, dayAgo);
		const remove = fs.rmSync;
		t.mock.method(fs, "rmSync", (target, options) => {
			if (target === leftover) throw Object.assign(new Error("busy"), { code: "EBUSY" });
			return remove(target, options);
		});

		await provisionFixture(configuration, {
			fetchRequest: async () => new Response(archive, { status: 200 }),
		});

		assert.ok(fs.existsSync(leftover));
	}));

test("a file system that doesn't say how much is free is tried", () =>
	withFixture(async ({ archive, configuration }) => {
		await provisionFixture(configuration, {
			fetchRequest: async () => new Response(archive, { status: 200 }),
			readRoom: () => ({ freeBytes: null, neededBytes: 308 * MB }),
		});
	}));

test("the room is read where the runtime will be, also before its folder exists", () =>
	withFixture(async ({ configuration }) => {
		const { runtimeRoot } = configuration;
		const there = claudeRuntimeRoom({ executableSize: 5 * MB, runtimeRoot });
		const missing = claudeRuntimeRoom({
			executableSize: 5 * MB,
			runtimeRoot: path.join(runtimeRoot, "not", "yet"),
		});

		assert.ok(there.freeBytes > 0);
		assert.ok(there.neededBytes > 5 * MB);
		assert.equal(missing.neededBytes, there.neededBytes);
		assert.ok(missing.freeBytes > 0);
	}));

/** Puts 3 MB that don't compress beside the program. */
const withJunk = (root) =>
	fs.writeFileSync(path.join(root, "source", "package", "junk"), randomBytes(3 * 1024 * 1024));

/** A response whose body ends as `pull` says. */
const streamed = (pull) => new Response(new ReadableStream({ pull }), { status: 200 });

for (const [what, reason, respond] of [
	["a connection that drops halfway", "download_failed", (archive) => {
		let sent = false;
		return streamed((controller) => {
			if (sent) controller.error(new Error("socket hang up"));
			else controller.enqueue(new Uint8Array(archive.subarray(0, archive.length / 2)));
			sent = true;
		});
	}],
	["a registry that refuses", "download_failed", () => new Response("no", { status: 503 })],
	["an answer that is no archive", "extract_failed", () => new Response("<html>", { status: 200 })],
	// One tar ends at once, another reads to the end first.
	["no archive and then a dropped connection", "extract_failed or download_failed", () => {
		let sent = false;
		return streamed(async (controller) => {
			if (sent) {
				await new Promise((resolve) => setTimeout(resolve, 200));
				controller.error(new Error("socket hang up"));
			} else controller.enqueue(new TextEncoder().encode("<html>".repeat(50_000)));
			sent = true;
		});
	}],
	["an archive cut short", "extract_failed", (archive) =>
		new Response(archive.subarray(0, archive.length / 2), { status: 200 })],
	["an archive far larger than the program", "archive_too_large", (_archive, root) => {
		withJunk(root);
		return new Response(packed(root, ["package/junk", `package/${binary}`]), { status: 200 });
	}],
]) {
	test(`${what} ends as ${reason} and leaves nothing behind`, () =>
		withFixture(async ({ archive, configuration, root }) => {
			await assert.rejects(
				provisionFixture(configuration, {
					fetchRequest: async () => respond(archive, root),
				}),
				(error) =>
					reason.split(" or ").includes(error.reason) &&
					error.detail.startsWith("Claude's chat runtime "),
			);
			assert.deepEqual(fs.readdirSync(configuration.runtimeRoot), []);
		}));
}

for (const [what, executableSize] of [
	["larger", -1],
	["smaller", 1],
]) {
	test(`a program ${what} than the SDK names is refused`, () =>
		withFixture(async ({ archive, configuration }) => {
			configuration.runtimeSource.executableSize += executableSize;
			await assert.rejects(
				provisionFixture(configuration, {
					fetchRequest: async () => new Response(archive, { status: 200 }),
				}),
				(error) => error.reason === "source_size_mismatch",
			);
			assert.deepEqual(fs.readdirSync(configuration.runtimeRoot), []);
		}));
}
