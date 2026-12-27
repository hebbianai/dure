import assert from "node:assert/strict";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";
import test from "node:test";
import { once } from "node:events";
import { spawn as spawnProcess } from "node:child_process";
import { fileURLToPath } from "node:url";

import { fixtureEndpoint, unixMode, windows } from "../../tests/fixtures/claude-host-test.mjs";
import { setPrivateMode } from "./program-launch.mjs";
import { fixtureClaudeExecutableIdentity } from "../../tests/fixtures/claude-executable-identity.mjs";
import {
	RELAY_PROOF_BYTES,
	RELAY_SUPPORTED_SIGNALS,
	RelayFrameDecoder,
	RelayFrameKind,
	encodeRelayFrame,
	relayChallenge,
	relayProof,
} from "./process-relay-protocol.mjs";
import { createClaudeRelaySpawner } from "./relay-spawned-process.mjs";

const identity = Object.freeze({
	runtimeGeneration: "runtime-test-1",
	queryEpoch: "query-test-1",
	relayId: "relay-test-1",
});
const standInCapability = "stand-in-capability-0123456789";
const relayBinary = process.env.DURE_CLAUDE_PROCESS_RELAY_BIN;
const fixtureDirectory = path.resolve(
	path.dirname(fileURLToPath(import.meta.url)),
	"../../tests/fixtures",
);
const fakeClaude = path.join(fixtureDirectory, "fake-claude-relay-child.mjs");
const nodeExecutableIdentity = fixtureClaudeExecutableIdentity(process.execPath);

async function waitForPath(target, label) {
	const deadline = Date.now() + 5_000;
	while (Date.now() < deadline) {
		if (fs.existsSync(target)) return;
		await new Promise((resolve) => setTimeout(resolve, 10));
	}
	throw new Error(`${label}_never_appeared`);
}

/** The relay's socket exists a moment before the relay listens on it. */
async function connectOnceListening(endpoint) {
	const deadline = Date.now() + 5_000;
	for (;;) {
		const socket = net.createConnection({ path: endpoint });
		try {
			await once(socket, "connect");
			return socket;
		} catch (error) {
			const missingPipe = windows && error?.code === "ENOENT";
			if ((!missingPipe && error?.code !== "ECONNREFUSED") || Date.now() >= deadline) throw error;
			await new Promise((resolve) => setTimeout(resolve, 10));
		}
	}
}

/** Reads exactly the `RELAY_PROOF_BYTES` the other end sends first. */
async function readProofPart(socket) {
	for (;;) {
		const part = socket.read(RELAY_PROOF_BYTES);
		if (part) return part.toString("ascii");
		await once(socket, "readable");
	}
}

async function waitForProcessAbsence(processId) {
	const deadline = Date.now() + 5_000;
	while (Date.now() < deadline) {
		try {
			process.kill(processId, 0);
		} catch (error) {
			if (error?.code === "ESRCH") return;
			throw error;
		}
		await new Promise((resolve) => setTimeout(resolve, 10));
	}
	throw new Error("fake_claude_survived_relay_exit");
}

async function withNativeRelay(run, expectedExitCode = 0) {
	const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-claude-native-relay-"));
	setPrivateMode(root, 0o700);
	const endpoint = fixtureEndpoint(root, "relay.sock");
	const capabilityFile = path.join(root, "capability");
	const launchCapability = `native-capability-${process.pid}-${Date.now()}`;
	fs.writeFileSync(capabilityFile, launchCapability, { mode: 0o600 });
	const relay = spawnProcess(
		relayBinary,
		[
			"--endpoint",
			endpoint,
			"--capability-file",
			capabilityFile,
			"--runtime-generation",
			identity.runtimeGeneration,
			"--query-epoch",
			identity.queryEpoch,
			"--relay-id",
			identity.relayId,
		],
		{ env: process.env, shell: false, stdio: ["ignore", "ignore", "pipe"] },
	);
	let relayStderr = "";
	relay.stderr.setEncoding("utf8");
	relay.stderr.on("data", (chunk) => {
		relayStderr += chunk;
	});
	const relayExit = once(relay, "exit");
	try {
		if (!windows) await waitForPath(endpoint, "relay_socket");
		await run({ endpoint, launchCapability, root });
		const [code, signal] = await relayExit;
		assert.equal(code, expectedExitCode, relayStderr);
		assert.equal(signal, null);
		assert.equal(relayStderr.includes(launchCapability), false);
		return relayStderr;
	} finally {
		if (relay.exitCode === null && relay.signalCode === null) relay.kill("SIGTERM");
		if (relay.exitCode === null && relay.signalCode === null) await relayExit;
		fs.rmSync(root, { recursive: true, force: true });
	}
}

function nativeSpawn(endpoint, launchCapability, stateDirectory, options = {}) {
	const abortController = options.abortController ?? new AbortController();
	const spawn = createClaudeRelaySpawner({
		endpoint,
		identity: options.identity ?? identity,
		launchCapability,
	});
	const child = spawn({
		command: process.execPath,
		commandIdentity: options.commandIdentity ?? nodeExecutableIdentity,
		args: [
			fakeClaude,
			"--state-dir",
			stateDirectory,
			"--mode",
			options.mode ?? "echo",
			"--exit-code",
			String(options.exitCode ?? 0),
		],
		cwd: process.cwd(),
		env: { ...process.env },
		signal: abortController.signal,
	});
	child.stdin.on("error", () => {});
	return { abortController, child };
}

/** Stands in for the relay at `endpoint`, which proves itself on Windows. */
function createRelayServer(endpoint, serve) {
	return net.createServer(async (socket) => {
		if (windows) {
			const challenge = await readProofPart(socket);
			socket.write(relayProof(standInCapability, endpoint, challenge));
		}
		serve(socket);
	});
}

function createEchoServer(endpoint, observeFrame = () => {}, exitCode = 0) {
	return createRelayServer(endpoint, (socket) => {
		const decoder = new RelayFrameDecoder();
		let relaySequence = 1;
		let stdoutSequence;
		socket.on("data", (chunk) => {
			for (const frame of decoder.push(chunk)) {
				observeFrame(frame);
				if (frame.kind === RelayFrameKind.hello) {
					socket.write(
						encodeRelayFrame({
							kind: RelayFrameKind.ready,
							sequence: relaySequence++,
							identity,
							metadata: { helloSequence: frame.sequence, pid: process.pid },
						}),
					);
				} else if (frame.kind === RelayFrameKind.stdin) {
					stdoutSequence = relaySequence;
					socket.write(
						encodeRelayFrame({
							kind: RelayFrameKind.stdinAck,
							sequence: relaySequence++,
							identity,
							metadata: { ackSequence: frame.sequence },
						}),
					);
					socket.write(
						encodeRelayFrame({
							kind: RelayFrameKind.stdout,
							sequence: relaySequence++,
							identity,
							payload: frame.payload,
						}),
					);
				} else if (
					frame.kind === RelayFrameKind.stdoutAck &&
					frame.metadata.ackSequence === stdoutSequence
				) {
					stdoutSequence = undefined;
				} else if ([RelayFrameKind.stdinEof, RelayFrameKind.signal].includes(frame.kind)) {
					const stop = frame.kind === RelayFrameKind.signal;
					socket.write(
						encodeRelayFrame({
							kind: stop ? RelayFrameKind.signalAck : RelayFrameKind.stdinEofAck,
							sequence: relaySequence++,
							identity,
							metadata: { ackSequence: frame.sequence },
						}),
					);
					socket.write(
						encodeRelayFrame({
							kind: RelayFrameKind.stdoutEof,
							sequence: relaySequence++,
							identity,
						}),
					);
					// Shaped as an older relay's Exit, which still carried
					// Claude's stderr tail.
					socket.end(
						encodeRelayFrame({
							kind: RelayFrameKind.exit,
							sequence: relaySequence++,
							identity,
							metadata: { code: stop ? 1 : exitCode, signal: null, stderrTruncated: true },
							payload: Buffer.from("an older relay's stderr tail"),
						}),
					);
				}
			}
		});
	});
}

async function withEchoRelay(run, observeFrame, exitCode) {
	const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-claude-relay-node-"));
	setPrivateMode(root, 0o700);
	const endpoint = fixtureEndpoint(root, "relay.sock");
	const server = createEchoServer(endpoint, observeFrame, exitCode);
	server.listen(endpoint);
	await once(server, "listening");
	setPrivateMode(endpoint, 0o600);
	try {
		await run(endpoint);
	} finally {
		server.close();
		await once(server, "close");
		fs.rmSync(root, { recursive: true, force: true });
	}
}

function delay(milliseconds) {
	return new Promise((resolve) => setTimeout(resolve, milliseconds));
}

test("relay codec reassembles fragmented binary frames with authoritative identity", () => {
	const encoded = encodeRelayFrame({
		kind: RelayFrameKind.stdout,
		sequence: 7,
		identity,
		metadata: { runtimeGeneration: "stale-runtime" },
		payload: Buffer.from([0, 1, 2, 255]),
	});
	const decoder = new RelayFrameDecoder();
	const frames = [];
	for (let offset = 0; offset < encoded.length; offset += 3) {
		frames.push(...decoder.push(encoded.subarray(offset, offset + 3)));
	}
	decoder.finish();
	assert.equal(frames.length, 1);
	assert.equal(frames[0].sequence, 7);
	assert.deepEqual(frames[0].identity, identity);
	assert.deepEqual(frames[0].payload, Buffer.from([0, 1, 2, 255]));
});

test("a relay endpoint cannot be relative to the host's working directory", () => {
	assert.throws(() => createClaudeRelaySpawner({
		endpoint: "relay.sock", identity, launchCapability: standInCapability,
	}), /endpoint_invalid/u);
});

test("the host sends nothing to a relay that doesn't prove itself first", async () => {
	const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-claude-relay-node-"));
	setPrivateMode(root, 0o700);
	const endpoint = fixtureEndpoint(root, "relay.sock");
	const prove = (challenge) => relayProof(standInCapability, endpoint, challenge);
	// The relay's half has the same example, in claude_process_relay/windows.rs.
	assert.equal(
		relayProof(
			standInCapability,
			"\\\\.\\pipe\\dure-00112233445566778899aabbccddeeff",
			"0123456789abcdef".repeat(4),
		),
		"0a8b05ecdf0472e7dd11c53d9a5d60fc8dd0e5c9cdd5154a1c9b99fa7164e44c",
	);
	let says;
	let received;
	let peer;
	const challenges = [];
	const server = net.createServer(async (socket) => {
		peer = socket;
		socket.on("error", () => {});
		challenges.push(await readProofPart(socket));
		socket.on("data", (chunk) => received.push(chunk));
		for (const part of says(challenges.at(-1))) socket.write(part);
	});
	server.listen(endpoint);
	await once(server, "listening");
	setPrivateMode(endpoint, 0o600);
	const start = (proofWaitMs) => {
		received = [];
		const child = createClaudeRelaySpawner(
			{ endpoint, identity, launchCapability: standInCapability },
			{ proofWaitMs, relayProves: true },
		)({
			command: process.execPath,
			commandIdentity: nodeExecutableIdentity,
			args: ["fake-claude"],
			cwd: process.cwd(),
			env: { DURE_RELAY_TEST: "1" },
			signal: new AbortController().signal,
		});
		child.stdin.on("error", () => {});
		return child;
	};
	try {
		for (const stranger of [
			(challenge) => [relayProof("another-capability-0123456789", endpoint, challenge)],
			(challenge) => [relayProof(standInCapability, `${endpoint}2`, challenge)],
			// What the relay once answered is no answer to another host.
			() => [prove(challenges[0])],
			() => ["0".repeat(RELAY_PROOF_BYTES)],
		]) {
			says = stranger;
			const [error] = await once(start(60_000), "error");
			assert.match(error.message, /relay_unproven/u);
			assert.deepEqual(received, []);
		}
		// One that says nothing, or stops halfway, is given up on.
		for (const silent of [() => [], (challenge) => [prove(challenge).slice(0, -1)]]) {
			says = silent;
			const [error] = await once(start(50), "error");
			assert.match(error.message, /relay_unproven/u);
			assert.deepEqual(received, []);
		}
		says = (challenge) => [prove(challenge).slice(0, 10), prove(challenge).slice(10)];
		const child = start(60_000);
		child.on("error", () => {});
		const heard = Date.now() + 5_000;
		while (received.length === 0 && Date.now() < heard) await delay(10);
		assert.equal(new Set(challenges).size, challenges.length);
		const [hello] = new RelayFrameDecoder().push(Buffer.concat(received));
		assert.equal(hello.kind, RelayFrameKind.hello);
		assert.equal(hello.metadata.launchCapability, standInCapability);
	} finally {
		peer?.destroy();
		server.close();
		fs.rmSync(root, { recursive: true, force: true });
	}
});

test("connection waits for a relay endpoint that binds after spawn", { timeout: 5_000 }, async () => {
	const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-claude-relay-node-"));
	setPrivateMode(root, 0o700);
	const endpoint = fixtureEndpoint(root, "relay.sock");
	const server = createEchoServer(endpoint);
	try {
		// The relay binds its endpoint only after its hmux session boots; the
		// spawner must wait out that boot instead of failing on the missing
		// socket (the pre-fix behavior).
		const spawn = createClaudeRelaySpawner({
			endpoint,
			identity,
			launchCapability: standInCapability,
		});
		const child = spawn({
			command: process.execPath,
			commandIdentity: nodeExecutableIdentity,
			args: ["fake-claude"],
			cwd: process.cwd(),
			env: { DURE_RELAY_TEST: "1" },
			signal: new AbortController().signal,
		});
		child.on("error", () => {});
		await delay(300);
		server.listen(endpoint);
		await once(server, "listening");
		setPrivateMode(endpoint, 0o600);

		const output = Promise.race([
			once(child.stdout, "data"),
			once(child.stdin, "error").then(([error]) => Promise.reject(error)),
		]);
		child.stdin.write(Buffer.from("late-endpoint-probe"));
		const [bytes] = await output;
		assert.equal(bytes.toString("utf8"), "late-endpoint-probe");
		const exited = once(child, "exit");
		child.stdin.end();
		assert.deepEqual(await exited, [0, null]);
	} finally {
		server.close();
		fs.rmSync(root, { recursive: true, force: true });
	}
});

test("connection waits for relay endpoint permission publication", { skip: unixMode, timeout: 5_000 }, async () => {
	const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-claude-relay-mode-"));
	setPrivateMode(root, 0o700);
	const endpoint = fixtureEndpoint(root, "relay.sock");
	const server = createEchoServer(endpoint);
	server.listen(endpoint);
	await once(server, "listening");
	setPrivateMode(endpoint, 0o660);
	try {
		const spawn = createClaudeRelaySpawner({
			endpoint,
			identity,
			launchCapability: standInCapability,
		});
		const child = spawn({
			command: process.execPath,
			commandIdentity: nodeExecutableIdentity,
			args: ["fake-claude"],
			cwd: process.cwd(),
			env: { DURE_RELAY_TEST: "1" },
			signal: new AbortController().signal,
		});
		child.on("error", () => {});
		await delay(100);
		setPrivateMode(endpoint, 0o600);

		const output = Promise.race([
			once(child.stdout, "data"),
			once(child.stdin, "error").then(([error]) => Promise.reject(error)),
		]);
		child.stdin.write(Buffer.from("permission-publication-probe"));
		const [bytes] = await output;
		assert.equal(bytes.toString("utf8"), "permission-publication-probe");
		const exited = once(child, "exit");
		child.stdin.end();
		assert.deepEqual(await exited, [0, null]);
	} finally {
		server.close();
		fs.rmSync(root, { recursive: true, force: true });
	}
});

test("virtual SpawnedProcess handshakes and preserves one stdin/stdout byte sequence", { timeout: 2_000 }, async () => {
	await withEchoRelay(async (endpoint) => {
		const spawn = createClaudeRelaySpawner({
			endpoint,
			identity,
			launchCapability: standInCapability,
		});
		const child = spawn({
			command: process.execPath,
			commandIdentity: nodeExecutableIdentity,
			args: ["fake-claude"],
			cwd: process.cwd(),
			env: { DURE_RELAY_TEST: "1" },
			signal: new AbortController().signal,
		});
		child.on("error", () => {});

		const output = Promise.race([
			once(child.stdout, "data"),
			once(child.stdin, "error").then(([error]) => Promise.reject(error)),
		]);
		child.stdin.write(Buffer.from("ordered-probe"));
		const [bytes] = await output;
		assert.equal(bytes.toString("utf8"), "ordered-probe");
		const exited = once(child, "exit");
		child.stdin.end();
		assert.deepEqual(await exited, [0, null]);
	});
});

test("only signed Windows exit codes become unsigned process statuses", async () => {
	for (const [exitPlatform, code, expected] of [
		["win32", -1073741819, 0xc0000005],
		["win32", -2147483648, 0x80000000],
		["win32", -2147483649, null],
		["win32", -1.5, null],
		["linux", -1073741819, null],
		["darwin", -1073741819, null],
	]) {
		await withEchoRelay(async (endpoint) => {
			const spawn = createClaudeRelaySpawner({
				endpoint, identity, launchCapability: standInCapability,
			}, { exitPlatform });
			const child = spawn({
				command: process.execPath, commandIdentity: nodeExecutableIdentity,
				args: [], env: {}, signal: new AbortController().signal,
			});
			const exited = new Promise((resolve, reject) => {
				child.once("exit", (status, signal) => resolve([status, signal]));
				child.once("error", reject);
			});
			child.stdin.end();
			if (expected === null) await assert.rejects(exited, /exit_invalid/u);
			else assert.deepEqual(await exited, [expected, null]);
			assert.equal(child.exitCode, expected);
		}, undefined, code);
	}
});

test("a relay stop remains requested when Windows reports only an exit code", { timeout: 5_000 }, async () => {
	for (const signal of RELAY_SUPPORTED_SIGNALS) {
		const frames = [];
		await withEchoRelay(async (endpoint) => {
			const spawn = createClaudeRelaySpawner({
				endpoint, identity, launchCapability: standInCapability,
			});
			const child = spawn({
				command: process.execPath, commandIdentity: nodeExecutableIdentity,
				args: [], env: {}, signal: new AbortController().signal,
			});
			const exited = once(child, "exit");
			assert.equal(child.kill(signal), true);
			assert.equal(child.kill(signal), false);
			assert.deepEqual(await exited, [1, null]);
			assert.equal(child.killed, true);
		}, (frame) => frames.push(frame));
		assert.deepEqual(frames.filter((f) => f.kind === RelayFrameKind.signal)
			.map((f) => f.metadata.signal), [signal]);
	}
});

test("a host failure travels on the stop frame sent after it is recorded", { timeout: 2_000 }, async () => {
	const frames = [];
	await withEchoRelay(
		async (endpoint) => {
			const spawn = createClaudeRelaySpawner({
				endpoint,
				identity,
				launchCapability: standInCapability,
			});
			const child = spawn({
				command: process.execPath,
				commandIdentity: nodeExecutableIdentity,
				args: ["fake-claude"],
				cwd: process.cwd(),
				env: { DURE_RELAY_TEST: "1" },
				signal: new AbortController().signal,
			});
			child.on("error", () => {});
			assert.throws(
				() => child.recordHostFailure("not a token"),
				/dure_claude_process_relay_host_failure_invalid/u,
			);
			const exited = once(child, "exit");
			// Input closes before the relay is ready; the failure recorded
			// after that still reaches the relay with the stop it ends.
			child.stdin.end();
			child.recordHostFailure("sdk_stream_failed:result_without_turn");
			child.recordHostFailure("host_server_closed");
			assert.deepEqual(await exited, [0, null]);
		},
		(frame) => frames.push(frame),
	);
	const eof = frames.find(({ kind }) => kind === RelayFrameKind.stdinEof);
	assert.equal(eof.metadata.failure, "sdk_stream_failed:result_without_turn");
});

test(
	"virtual SpawnedProcess releases stdin and stdout only across matching credits",
	{ timeout: 2_000 },
	async () => {
		const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-claude-relay-credit-"));
		setPrivateMode(root, 0o700);
		const endpoint = fixtureEndpoint(root, "relay.sock");
		let peer;
		let relaySequence = 1;
		let resolveReady;
		let resolveStdin;
		let resolveStdoutAck;
		let resolveStdinEof;
		const ready = new Promise((resolve) => {
			resolveReady = resolve;
		});
		const stdinFrame = new Promise((resolve) => {
			resolveStdin = resolve;
		});
		const stdoutAck = new Promise((resolve) => {
			resolveStdoutAck = resolve;
		});
		const stdinEof = new Promise((resolve) => {
			resolveStdinEof = resolve;
		});
		const server = createRelayServer(endpoint, (socket) => {
			peer = socket;
			const decoder = new RelayFrameDecoder();
			socket.on("data", (chunk) => {
				for (const frame of decoder.push(chunk)) {
					if (frame.kind === RelayFrameKind.hello) {
						socket.write(
							encodeRelayFrame({
								kind: RelayFrameKind.ready,
								sequence: relaySequence++,
								identity,
								metadata: { helloSequence: frame.sequence, pid: process.pid },
							}),
						);
						resolveReady();
					} else if (frame.kind === RelayFrameKind.stdin) {
						resolveStdin(frame);
					} else if (frame.kind === RelayFrameKind.stdoutAck) {
						resolveStdoutAck(frame);
					} else if (frame.kind === RelayFrameKind.stdinEof) {
						resolveStdinEof(frame);
					}
				}
			});
		});
		server.listen(endpoint);
		await once(server, "listening");
		setPrivateMode(endpoint, 0o600);
		try {
			const spawn = createClaudeRelaySpawner({
				endpoint,
				identity,
				launchCapability: standInCapability,
			});
			const child = spawn({
				command: process.execPath,
				commandIdentity: nodeExecutableIdentity,
				args: ["fake-claude"],
				cwd: process.cwd(),
				env: { DURE_RELAY_TEST: "1" },
				signal: new AbortController().signal,
			});
			child.on("error", () => {});
			child.stdin.on("error", () => {});
			await ready;

			let writeCompleted = false;
			child.stdin.write(Buffer.from("held-input"), () => {
				writeCompleted = true;
			});
			const heldStdin = await stdinFrame;
			await delay(20);
			assert.equal(writeCompleted, false);
			peer.write(
				encodeRelayFrame({
					kind: RelayFrameKind.stdinAck,
					sequence: relaySequence++,
					identity,
					metadata: { ackSequence: heldStdin.sequence },
				}),
			);
			while (!writeCompleted) await delay(1);

			const stdoutSequence = relaySequence;
			peer.write(
				encodeRelayFrame({
					kind: RelayFrameKind.stdout,
					sequence: relaySequence++,
					identity,
					payload: Buffer.alloc(64 * 1024, 0x62),
				}),
			);
			let stdoutWasAcknowledged = false;
			stdoutAck.then(() => {
				stdoutWasAcknowledged = true;
			});
			await delay(20);
			assert.equal(stdoutWasAcknowledged, false);
			let output = child.stdout.read(64 * 1024);
			if (!output) {
				await once(child.stdout, "readable");
				output = child.stdout.read(64 * 1024);
			}
			assert.ok(output);
			assert.equal(output.length, 64 * 1024);
			const heldStdoutAck = await stdoutAck;
			assert.equal(heldStdoutAck.metadata.ackSequence, stdoutSequence);

			const exited = once(child, "exit");
			child.stdin.end();
			const eof = await stdinEof;
			peer.write(
				encodeRelayFrame({
					kind: RelayFrameKind.stdinEofAck,
					sequence: relaySequence++,
					identity,
					metadata: { ackSequence: eof.sequence },
				}),
			);
			peer.write(
				encodeRelayFrame({
					kind: RelayFrameKind.stdoutEof,
					sequence: relaySequence++,
					identity,
				}),
			);
			peer.end(
				encodeRelayFrame({
					kind: RelayFrameKind.exit,
					sequence: relaySequence++,
					identity,
					metadata: { code: 0, signal: null, stderrTruncated: false },
				}),
			);
			assert.deepEqual(await exited, [0, null]);
		} finally {
			peer?.destroy();
			server.close();
			await once(server, "close");
			fs.rmSync(root, { recursive: true, force: true });
		}
	},
);

// The relay owns the order in which Claude's output and its exit reach the
// host: the end of the output only after the host acknowledged the last
// bytes, the exit only after that end. The driver relies on it (#3633): it
// records Claude's exit the moment it hears of it, so an exit that overtook
// output would leave that output out of the turn. A relay that sends them
// out of that order is a failed transport here, and never an exit.
test(
	"the host's side refuses the end of Claude's output and its exit out of the relay's order",
	{ timeout: 5_000 },
	async () => {
		// As many bytes as stdout holds: with no reader, their
		// acknowledgement waits.
		const held = { kind: RelayFrameKind.stdout, payload: Buffer.alloc(64 * 1024, 0x62) };
		const line = { kind: RelayFrameKind.stdout, payload: Buffer.from("{}\n") };
		const end = { kind: RelayFrameKind.stdoutEof };
		const exit = {
			kind: RelayFrameKind.exit,
			metadata: { code: 0, signal: null, stderrTruncated: false },
		};
		for (const [name, frames, refusal] of [
			["the end before the last bytes are acknowledged", [held, end, exit], /stdout_eof_invalid/u],
			["the exit before the last bytes are acknowledged", [held, exit], /exit_invalid/u],
			["the exit before the end", [line, exit], /exit_invalid/u],
			["more bytes before the last are acknowledged", [held, line], /stdout_flow_control_invalid/u],
		]) {
			const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-claude-relay-order-"));
			setPrivateMode(root, 0o700);
			const endpoint = fixtureEndpoint(root, "relay.sock");
			let peer;
			const server = createRelayServer(endpoint, (socket) => {
				peer = socket;
				const decoder = new RelayFrameDecoder();
				let relaySequence = 1;
				socket.on("error", () => {});
				socket.on("data", (chunk) => {
					for (const frame of decoder.push(chunk)) {
						if (frame.kind !== RelayFrameKind.hello) continue;
						socket.write(
							encodeRelayFrame({
								kind: RelayFrameKind.ready,
								sequence: relaySequence++,
								identity,
								metadata: { helloSequence: frame.sequence, pid: process.pid },
							}),
						);
						for (const sent of frames) {
							socket.write(encodeRelayFrame({ ...sent, sequence: relaySequence++, identity }));
						}
					}
				});
			});
			server.listen(endpoint);
			await once(server, "listening");
			setPrivateMode(endpoint, 0o600);
			try {
				const spawn = createClaudeRelaySpawner({
					endpoint,
					identity,
					launchCapability: standInCapability,
				});
				const child = spawn({
					command: process.execPath,
					commandIdentity: nodeExecutableIdentity,
					args: ["fake-claude"],
					cwd: process.cwd(),
					env: { DURE_RELAY_TEST: "1" },
					signal: new AbortController().signal,
				});
				child.stdin.on("error", () => {});
				let exited = false;
				// What the process reports first: the refusal, or the exit
				// a relay out of order must not get through.
				const first = await new Promise((resolve) => {
					child.on("error", (error) => resolve(error.message));
					child.on("exit", () => {
						exited = true;
						resolve("exit");
					});
				});
				assert.match(first, refusal, name);
				await delay(20);
				assert.equal(exited, false, name);
				assert.equal(child.exitCode, null, name);
			} finally {
				peer?.destroy();
				server.close();
				await once(server, "close");
				fs.rmSync(root, { recursive: true, force: true });
			}
		}
	},
);

test(
	"virtual process exit settles an unacknowledged stdin write",
	{ timeout: 2_000 },
	async () => {
		const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-claude-relay-early-exit-"));
		setPrivateMode(root, 0o700);
		const endpoint = fixtureEndpoint(root, "relay.sock");
		let peer;
		let relaySequence = 1;
		const server = createRelayServer(endpoint, (socket) => {
			peer = socket;
			const decoder = new RelayFrameDecoder();
			socket.on("data", (chunk) => {
				for (const frame of decoder.push(chunk)) {
					if (frame.kind === RelayFrameKind.hello) {
						socket.write(
							encodeRelayFrame({
								kind: RelayFrameKind.ready,
								sequence: relaySequence++,
								identity,
								metadata: { helloSequence: frame.sequence, pid: process.pid },
							}),
						);
					} else if (frame.kind === RelayFrameKind.stdin) {
						socket.end(
							Buffer.concat([
								encodeRelayFrame({
									kind: RelayFrameKind.stdoutEof,
									sequence: relaySequence++,
									identity,
								}),
								encodeRelayFrame({
									kind: RelayFrameKind.exit,
									sequence: relaySequence++,
									identity,
									metadata: { code: 0, signal: null, stderrTruncated: false },
								}),
							]),
						);
					}
				}
			});
		});
		server.listen(endpoint);
		await once(server, "listening");
		setPrivateMode(endpoint, 0o600);
		try {
			const spawn = createClaudeRelaySpawner({
				endpoint,
				identity,
				launchCapability: standInCapability,
			});
			const child = spawn({
				command: process.execPath,
				commandIdentity: nodeExecutableIdentity,
				args: ["fake-claude"],
				cwd: process.cwd(),
				env: { DURE_RELAY_TEST: "1" },
				signal: new AbortController().signal,
			});
			child.on("error", () => {});
			child.stdin.on("error", () => {});
			const exited = once(child, "exit");
			const writeResult = new Promise((resolve) => {
				child.stdin.write(Buffer.from("pending-input"), (error) => resolve(error ?? null));
			});
			assert.deepEqual(await exited, [0, null]);
			const result = await Promise.race([
				writeResult,
				delay(50).then(() => "write-remained-pending"),
			]);
			assert.ok(result instanceof Error, String(result));
		} finally {
			peer?.destroy();
			server.close();
			await once(server, "close");
			fs.rmSync(root, { recursive: true, force: true });
		}
	},
);

test(
	"a relay that vanishes mid-stream fails only its own process, never the host",
	{ timeout: 2_000 },
	async () => {
		const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-claude-relay-vanish-"));
		setPrivateMode(root, 0o700);
		const endpoint = fixtureEndpoint(root, "relay.sock");
		let relaySequence = 1;
		const server = createRelayServer(endpoint, (socket) => {
			const decoder = new RelayFrameDecoder();
			socket.on("data", (chunk) => {
				for (const frame of decoder.push(chunk)) {
					if (frame.kind !== RelayFrameKind.hello) continue;
					socket.write(
						encodeRelayFrame({
							kind: RelayFrameKind.ready,
							sequence: relaySequence++,
							identity,
							metadata: { helloSequence: frame.sequence, pid: process.pid },
						}),
					);
					// A relay signalled from outside its host ends without an
					// exit frame: its transport closes mid-stream.
					socket.end(
						encodeRelayFrame({
							kind: RelayFrameKind.stdout,
							sequence: relaySequence++,
							identity,
							payload: Buffer.from('{"type":"keep_alive"}\n'),
						}),
					);
				}
			});
		});
		server.listen(endpoint);
		await once(server, "listening");
		setPrivateMode(endpoint, 0o600);
		try {
			const spawn = createClaudeRelaySpawner({
				endpoint,
				identity,
				launchCapability: standInCapability,
			});
			const child = spawn({
				command: process.execPath,
				commandIdentity: nodeExecutableIdentity,
				args: ["fake-claude"],
				cwd: process.cwd(),
				env: { DURE_RELAY_TEST: "1" },
				signal: new AbortController().signal,
			});
			// The pinned Agent SDK listens on the process and its stdin, reads
			// stdout through readline, and closes that reader on the first
			// process error, leaving stdout with no listener of its own.
			child.stdin.on("error", () => {});
			const lines = readline.createInterface({ input: child.stdout });
			const received = [];
			lines.on("line", (line) => received.push(line));
			const failed = new Promise((resolve) => {
				child.on("error", (error) => {
					lines.close();
					resolve(error);
				});
			});
			const error = await failed;
			assert.match(error.message, /transport_closed/u);
			// An error event nobody handles would surface here as an uncaught
			// exception, which fails this test as it ended the shared host.
			await delay(50);
			assert.deepEqual(received, ['{"type":"keep_alive"}']);
		} finally {
			server.close();
			await once(server, "close");
			fs.rmSync(root, { recursive: true, force: true });
		}
	},
);

test(
	"native relay preserves chunked bytes, EOF, and nonzero exit",
	{ skip: !relayBinary, timeout: 10_000 },
	async () => {
		await withNativeRelay(async ({ endpoint, launchCapability, root }) => {
			const stateDirectory = path.join(root, "child-state");
			fs.mkdirSync(stateDirectory, { mode: 0o700 });
			const { child } = nativeSpawn(
				endpoint,
				launchCapability,
				stateDirectory,
				{ exitCode: 23 },
			);
			const input = Buffer.concat([
				Buffer.from("prefix-"),
				Buffer.alloc(150_000, 0x61),
				Buffer.from("-suffix"),
			]);
			const output = [];
			child.stdout.on("data", (chunk) => output.push(chunk));
			const exited = once(child, "exit");
			child.stdin.end(input);
			assert.deepEqual(await exited, [23, null]);
			assert.deepEqual(Buffer.concat(output), input);
			assert.equal(child.exitCode, 23);
			assert.equal(child.signalCode, null);
		});
	},
);

function assertStopped([code, signal]) {
	if (windows) {
		assert.ok(Number.isSafeInteger(code) && code >= 0);
		assert.equal(signal, null);
	} else {
		assert.deepEqual([code, signal], [null, "SIGTERM"]);
	}
}

test(
	"native relay forwards SIGTERM and the SDK forwarded abort exactly once",
	{ skip: !relayBinary, timeout: 10_000 },
	async () => {
		for (const action of ["signal", "abort"]) {
			await withNativeRelay(async ({ endpoint, launchCapability, root }) => {
				const stateDirectory = path.join(root, "child-state");
				fs.mkdirSync(stateDirectory, { mode: 0o700 });
				const runtime = nativeSpawn(endpoint, launchCapability, stateDirectory, {
					mode: "wait",
				});
				await waitForPath(path.join(stateDirectory, "child.json"), "child_marker");
				let exitCount = 0;
				runtime.child.on("exit", () => {
					exitCount += 1;
				});
				const exited = once(runtime.child, "exit");
				if (action === "signal") assert.equal(runtime.child.kill("SIGTERM"), true);
				else runtime.abortController.abort();
				assertStopped(await exited);
				assert.equal(runtime.child.killed, true);
				assert.equal(exitCount, 1);
			});
		}
	},
);

test(
	"native relay exits with a failing status when its child ends without a host request",
	{ skip: !relayBinary, timeout: 10_000 },
	async () => {
		for (const [exitCode, relayExitCode] of [
			[0, 69],
			[23, 23],
		]) {
			await withNativeRelay(async ({ endpoint, launchCapability, root }) => {
				const stateDirectory = path.join(root, "child-state");
				fs.mkdirSync(stateDirectory, { mode: 0o700 });
				const { child } = nativeSpawn(endpoint, launchCapability, stateDirectory, {
					mode: "exit",
					exitCode,
				});
				child.stdout.resume();
				assert.deepEqual(await once(child, "exit"), [exitCode, null]);
			}, relayExitCode);
		}
	},
);

test(
	"native relay reports its child's exit while a process the child started keeps its output open",
	{ skip: !relayBinary, timeout: 10_000 },
	async () => {
		for (const mode of ["leave-stdout", "leave-stderr"]) {
			await withNativeRelay(async ({ endpoint, launchCapability, root }) => {
				const stateDirectory = path.join(root, "child-state");
				fs.mkdirSync(stateDirectory, { mode: 0o700 });
				const { child } = nativeSpawn(endpoint, launchCapability, stateDirectory, {
					mode,
					exitCode: 23,
				});
				const output = [];
				child.stdout.on("data", (chunk) => output.push(chunk));
				const exited = once(child, "exit");
				const markerPath = path.join(stateDirectory, "leftover.json");
				await waitForPath(markerPath, "leftover_marker");
				const leftover = JSON.parse(fs.readFileSync(markerPath, "utf8")).pid;
				// An exit held back comes only once this ended the leftover.
				let heldBack = false;
				const guard = setTimeout(() => {
					heldBack = true;
					process.kill(leftover, "SIGKILL");
				}, 4_000);
				try {
					assert.deepEqual(await exited, [23, null], mode);
					assert.equal(heldBack, false, mode);
					assert.equal(Buffer.concat(output).toString("utf8"), "last words", mode);
					// Throws if the relay ended it.
					process.kill(leftover, 0);
				} finally {
					clearTimeout(guard);
					if (!heldBack) process.kill(leftover, "SIGKILL");
				}
			}, 23);
		}
	},
);

test(
	"native relay exits with the host failure status when its host ends the child on a failure",
	{ skip: !relayBinary, timeout: 10_000 },
	async () => {
		for (const action of ["input", "abort"]) {
			const relayStderr = await withNativeRelay(async ({ endpoint, launchCapability, root }) => {
				const stateDirectory = path.join(root, "child-state");
				fs.mkdirSync(stateDirectory, { mode: 0o700 });
				const runtime = nativeSpawn(endpoint, launchCapability, stateDirectory, {
					mode: action === "input" ? "echo" : "wait",
				});
				runtime.child.stdout.resume();
				await waitForPath(path.join(stateDirectory, "child.json"), "child_marker");
				const exited = once(runtime.child, "exit");
				runtime.child.recordHostFailure("sdk_stream_failed:result_without_turn");
				if (action === "input") runtime.child.stdin.end();
				else runtime.abortController.abort();
				if (action === "input") assert.deepEqual(await exited, [0, null]);
				else assertStopped(await exited);
			}, 76);
			assert.match(relayStderr, /on a host failure: sdk_stream_failed:result_without_turn/u);
		}
	},
);

test(
	"native relay rejects a replaced executable identity before spawning Claude",
	{ skip: !relayBinary, timeout: 10_000 },
	async () => {
		await withNativeRelay(async ({ endpoint, launchCapability, root }) => {
			const stateDirectory = path.join(root, "child-state");
			fs.mkdirSync(stateDirectory, { mode: 0o700 });
			const commandIdentity = {
				...nodeExecutableIdentity,
				inode: (BigInt(nodeExecutableIdentity.inode) + 1n).toString(),
			};
			const { child } = nativeSpawn(endpoint, launchCapability, stateDirectory, {
				commandIdentity,
			});
			const [error] = await once(child, "error");
			assert.match(error.message, /remote_launch_rejected/u);
			assert.equal(fs.existsSync(path.join(stateDirectory, "child.json")), false);
		}, 70);
	},
);

test(
	"native relay rejects a stale identity before spawning Claude",
	{ skip: !relayBinary, timeout: 10_000 },
	async () => {
		await withNativeRelay(async ({ endpoint, launchCapability, root }) => {
			const stateDirectory = path.join(root, "child-state");
			fs.mkdirSync(stateDirectory, { mode: 0o700 });
			const { child } = nativeSpawn(endpoint, launchCapability, stateDirectory, {
				identity: { ...identity, queryEpoch: "stale-query" },
			});
			const [error] = await once(child, "error");
			assert.match(error.message, /stale_identity|transport_closed/);
			assert.equal(fs.existsSync(path.join(stateDirectory, "child.json")), false);
		}, 70);
	},
);

test(
	"native relay terminates its child when the SDK host channel disconnects",
	{ skip: !relayBinary, timeout: 10_000 },
	async () => {
		let childProcessId;
		await withNativeRelay(async ({ endpoint, launchCapability, root }) => {
			const stateDirectory = path.join(root, "child-state");
			fs.mkdirSync(stateDirectory, { mode: 0o700 });
			const socket = await connectOnceListening(endpoint);
			if (windows) {
				const challenge = relayChallenge();
				socket.write(challenge);
				const proof = await readProofPart(socket);
				assert.equal(proof, relayProof(launchCapability, endpoint, challenge));
			}
			const decoder = new RelayFrameDecoder();
			const ready = new Promise((resolve, reject) => {
				socket.on("data", (chunk) => {
					try {
						for (const frame of decoder.push(chunk)) {
							if (frame.kind === RelayFrameKind.ready) resolve(frame);
						}
					} catch (error) {
						reject(error);
					}
				});
			});
			socket.write(
				encodeRelayFrame({
					kind: RelayFrameKind.hello,
					sequence: 1,
					identity,
					metadata: { launchCapability },
					payload: Buffer.from(
						JSON.stringify({
							command: process.execPath,
							commandIdentity: nodeExecutableIdentity,
							args: [
								fakeClaude,
								"--state-dir",
								stateDirectory,
								"--mode",
								"wait",
								"--exit-code",
								"0",
							],
							cwd: process.cwd(),
							env: { ...process.env },
						}),
					),
				}),
			);
			await ready;
			const markerPath = path.join(stateDirectory, "child.json");
			await waitForPath(markerPath, "child_marker");
			childProcessId = JSON.parse(fs.readFileSync(markerPath, "utf8")).pid;
			socket.destroy();
		}, 70);
		await waitForProcessAbsence(childProcessId);
	},
);
