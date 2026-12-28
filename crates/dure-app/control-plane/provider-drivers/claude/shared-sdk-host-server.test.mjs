import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { fixtureEndpoint, installFixture, unixMode, windows } from "../../tests/fixtures/claude-host-test.mjs";
import { isEndpoint, setPrivateMode } from "./program-launch.mjs";
import { claudeRuntimeTarget } from "./claude-runtime-artifact.mjs";
import { serveSharedSdkHostProcess, sharedSdkHostProcessArguments } from "./shared-sdk-host-process.mjs";
import { connectSharedClaudeSdkHost } from "./shared-sdk-host-client.mjs";
import { HostFrameDecoder, encodeHostFrame } from "./sdk-host-protocol.mjs";
import { loadPinnedClaudeSdk } from "./sdk-runtime.mjs";
import { startProductionSharedClaudeSdkHost } from "./shared-sdk-host-production.mjs";
import { startSharedClaudeSdkHostServer } from "./shared-sdk-host-server.mjs";

const hostGeneration = "host-server-test-1";
const capability = "sdk-host-server-capability-0123456789";
const queryIdentity = Object.freeze({
	runtimeGeneration: "runtime-server-test-1",
	queryEpoch: "query-server-test-1",
	relayId: "relay-server-test-1",
});

function agentSdkError(reason) {
	const error = new Error(`dure_claude_agent_sdk_${reason}`);
	error.code = "DURE_CLAUDE_AGENT_SDK_CONTRACT";
	return error;
}

function passiveInteractionControls() {
	return {
		async answerInteraction() {
			throw agentSdkError("interaction_stale");
		},
		async interruptTurn() {
			return {
				cancelledMessageIds: [],
				receiptAvailable: false,
				stillQueuedMessageIds: [],
			};
		},
		backgroundTaskCount() {
			return 0;
		},
		pendingInteractionCount() {
			return 0;
		},
		pendingInteractions() {
			return [];
		},
	};
}

function createQueryFactory() {
	return async ({ emit, terminal }) => {
		let closed = false;
		return {
			...passiveInteractionControls(),
			async startTurn({ input }) {
				emit("assistant_delta", { text: input.toUpperCase() });
				return { stopReason: "end_turn" };
			},
			async close() {
				if (closed) return;
				closed = true;
				terminal({ code: 0, signal: null });
			},
			async invalidate(reason) {
				if (closed) return;
				closed = true;
				terminal({ reason });
			},
		};
	};
}

function createBoundary() {
	const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-claude-sdk-host-"));
	setPrivateMode(root, 0o700);
	const endpoint = fixtureEndpoint(root, "host.sock");
	const capabilityFile = path.join(root, "host-capability");
	fs.writeFileSync(capabilityFile, capability, { flag: "wx", mode: 0o600 });
	return { capabilityFile, endpoint, root, stateDirectory: root };
}

function connection(endpoint, clientGeneration, cursors = {}) {
	return connectSharedClaudeSdkHost({
		capability,
		clientGeneration,
		cursors,
		endpoint,
		hostGeneration,
	});
}

async function waitForCondition(predicate) {
	const deadline = Date.now() + 1_000;
	while (Date.now() < deadline) {
		if (await predicate()) return;
		await new Promise((resolve) => setTimeout(resolve, 1));
	}
	throw new Error("shared_sdk_host_condition_timeout");
}

test("only an exact local Dure pipe names a Windows host or relay", () => {
	const pipe = "\\\\.\\pipe\\dure-0123456789abcdef0123456789abcdef";
	assert.ok(isEndpoint(pipe, "win32"));
	for (const invalid of [
		"/tmp/host.sock", "C:\\host.sock", pipe.toUpperCase(), pipe.slice(1),
		pipe.replace(".", "remote"), pipe.replace("pipe", "PIPE"), pipe.replace("a", "A"),
		pipe.slice(0, -1), pipe + "0", pipe + "\n", pipe + "\\child", pipe.replaceAll("\\", "/"),
	]) assert.equal(isEndpoint(invalid, "win32"), false, invalid);
	for (const platform of ["darwin", "linux"]) {
		assert.ok(isEndpoint("/tmp/host.sock", platform));
		assert.equal(isEndpoint(pipe, platform), false);
	}
});

test("an idle peer loses the connection at the attach deadline", async () => {
	const boundary = createBoundary();
	const server = await startSharedClaudeSdkHostServer({
		...boundary, createQuery: createQueryFactory(), hostGeneration, attachTimeoutMs: 50,
	});
	try {
		const peer = net.createConnection(boundary.endpoint);
		peer.resume();
		await once(peer, "close", { signal: AbortSignal.timeout(2_000) });
		assert.equal(peer.bytesRead, 0);
	} finally {
		await server.close();
		fs.rmSync(boundary.root, { force: true, recursive: true });
	}
});

test("a relative host endpoint is refused before resolving process arguments", () => {
	const boundary = createBoundary();
	try {
		assert.throws(() => sharedSdkHostProcessArguments([
			"--state-dir", boundary.root, "--endpoint", "host.sock",
			"--capability-file", boundary.capabilityFile, "--host-generation", hostGeneration,
		]), /invalid_arguments/u);
	} finally {
		fs.rmSync(boundary.root, { recursive: true });
	}
});

test("the listener precedes host.json and an empty supervisor probe leaves the host available", async (t) => {
	const boundary = createBoundary();
	const marker = path.join(boundary.root, "host.json");
	const events = [];
	const create = net.createServer;
	t.mock.method(net, "createServer", (...args) =>
		create(...args).once("listening", () => events.push("listening")));
	const rename = fs.renameSync;
	t.mock.method(fs, "renameSync", (from, to) => {
		if (to === marker) events.push("publish");
		return rename(from, to);
	});
	const server = await startSharedClaudeSdkHostServer({
		...boundary, createQuery: createQueryFactory(), hostGeneration,
	});
	const serving = serveSharedSdkHostProcess({
		options: { hostGeneration, stateDirectory: boundary.root }, server, fixture: true,
	});
	try {
		assert.deepEqual(events, ["listening", "publish"]);
		assert.equal(JSON.parse(fs.readFileSync(marker)).hostGeneration, hostGeneration);
		const probe = net.createConnection(boundary.endpoint);
		probe.resume();
		await once(probe, "connect");
		probe.end();
		await once(probe, "close");
		assert.equal(probe.bytesRead, 0);
		const { client, snapshot } = await connection(boundary.endpoint, "after-probe");
		assert.deepEqual(snapshot.queries, []);
		await client.detach();
	} finally {
		await server.close();
		await serving;
	}
});

test("no bytes go to a peer without an authenticated attach frame", async () => {
	const boundary = createBoundary();
	const server = await startSharedClaudeSdkHostServer({
		...boundary, createQuery: createQueryFactory(), hostGeneration, attachTimeoutMs: 600_000,
	});
	try {
		const attach = { kind: "attach", requestSequence: 1, hostGeneration, clientGeneration: "test", capability };
		const { capability: _, ...without } = attach;
		const proven = encodeHostFrame({ ...attach, requestSequence: 2 });
		// The deadline is far away: each of these closes the connection itself.
		for (const bytes of [
			encodeHostFrame({ ...attach, capability: "wrong" }),
			encodeHostFrame({ ...attach, capability: "" }),
			encodeHostFrame({ ...attach, capability: capability.slice(0, -1) }),
			encodeHostFrame({ ...attach, capability: `${capability}0` }),
			encodeHostFrame({ ...attach, capability: [capability] }),
			encodeHostFrame(without),
			encodeHostFrame({ ...attach, kind: "request" }),
			Buffer.concat([encodeHostFrame({ ...attach, capability: "wrong" }), proven]),
		]) {
			const peer = net.createConnection(boundary.endpoint);
			peer.resume();
			await once(peer, "connect");
			peer.write(bytes);
			await once(peer, "close", { signal: AbortSignal.timeout(2_000) });
			assert.equal(peer.bytesRead, 0);
		}
	} finally {
		await server.close();
		fs.rmSync(boundary.root, { force: true, recursive: true });
	}
});

test("connections that never prove themselves don't keep a controller out", { timeout: 20_000 }, async () => {
	const boundary = createBoundary();
	const server = await startSharedClaudeSdkHostServer({
		...boundary, createQuery: createQueryFactory(), hostGeneration, attachTimeoutMs: 600_000,
	});
	const strangers = [];
	const gone = [];
	try {
		for (let count = 0; count < 20; count += 1) {
			const peer = net.createConnection(boundary.endpoint);
			peer.on("error", () => {});
			gone.push(once(peer, "close"));
			peer.resume();
			strangers.push(peer);
			await once(peer, "connect");
		}
		// The oldest gave way, and the rest still wait.
		await Promise.all(gone.slice(0, 4));
		const { client } = await connection(boundary.endpoint, "attached");
		assert.deepEqual((await client.snapshot()).queries, []);
		await client.detach();
	} finally {
		for (const peer of strangers) peer.destroy();
		await server.close();
		fs.rmSync(boundary.root, { force: true, recursive: true });
	}
});

test("a controller with the capability hears why the host refused its attach", async () => {
	const boundary = createBoundary();
	const server = await startSharedClaudeSdkHostServer({
		...boundary, createQuery: createQueryFactory(), hostGeneration,
	});
	try {
		await assert.rejects(connection(boundary.endpoint, ""), /remote_client_generation_invalid/u);
		await assert.rejects(connection(boundary.endpoint, "bad-cursor", { query: -1 }), /remote_event_cursor_invalid/u);
		const { client } = await connection(boundary.endpoint, "attached");
		await assert.rejects(connection(boundary.endpoint, "second"), /remote_client_already_attached/u);
		assert.deepEqual((await client.snapshot()).queries, []);
		await client.detach();
		await server.host.fail("test_failure");
		await assert.rejects(connection(boundary.endpoint, "failed"), /remote_failed/u);
	} finally {
		await server.close();
		fs.rmSync(boundary.root, { force: true, recursive: true });
	}
});

test("an attach waiting to be read at the deadline survives the next event loop turn", async (t) => {
	const boundary = createBoundary();
	t.mock.timers.enable({ apis: ["setTimeout"] });
	const create = net.createServer;
	t.mock.method(net, "createServer", (...args) => create(...args).once("connection", (socket) => {
		// Simulate the deadline expiring just before the waiting data is dispatched.
		socket.prependOnceListener("data", () => t.mock.timers.tick(10_000));
	}));
	const server = await startSharedClaudeSdkHostServer({
		...boundary, createQuery: createQueryFactory(), hostGeneration,
	});
	try {
		const { client } = await connection(boundary.endpoint, "attached");
		await new Promise((resolve) => setImmediate(resolve));
		assert.deepEqual((await client.snapshot()).queries, []);
		await client.detach();
	} finally {
		await server.close();
		fs.rmSync(boundary.root, { force: true, recursive: true });
	}
});

test("a capability outside the host boundary is left alone", async () => {
	const boundary = createBoundary();
	try {
		const other = path.join(boundary.root, "other");
		fs.mkdirSync(other, { mode: 0o700 });
		const capabilityFile = path.join(other, "capability");
		fs.writeFileSync(capabilityFile, capability, { mode: 0o600 });
		await assert.rejects(startSharedClaudeSdkHostServer({
			...boundary, capabilityFile, createQuery: createQueryFactory(), hostGeneration,
		}), /capability_boundary_mismatch/u);
		assert.equal(fs.readFileSync(capabilityFile, "utf8"), capability);
	} finally {
		fs.rmSync(boundary.root, { recursive: true });
	}
});

test("DCH1 codec reassembles fragmented bounded JSON frames", () => {
	const source = {
		hostGeneration,
		kind: "event",
		payload: { text: "fragmented-한글" },
		serverSequence: 7,
	};
	const encoded = encodeHostFrame(source);
	const decoder = new HostFrameDecoder();
	const frames = [];
	for (let offset = 0; offset < encoded.length; offset += 3) {
		frames.push(...decoder.push(encoded.subarray(offset, offset + 3)));
	}
	decoder.finish();
	assert.deepEqual(frames, [source]);

	const invalidUtf8 = Buffer.from([0x44, 0x43, 0x48, 0x31, 0, 0, 0, 1, 0xff]);
	assert.throws(
		() => new HostFrameDecoder().push(invalidUtf8),
		/dure_claude_sdk_host_protocol_json_invalid/u,
	);
});

test("a refused bind tells why in the host's own words, and only then", async () => {
	const boundary = createBoundary();
	const failure = new Error("dure_claude_runtime_provision_no_room");
	const server = await startSharedClaudeSdkHostServer({
		...boundary,
		createQuery: async () => {
			throw failure;
		},
		hostGeneration,
	});
	try {
		const { client } = await connection(boundary.endpoint, "client-server-refusal");
		const refusal = () =>
			client.bind({ identity: queryIdentity, cwd: path.resolve("/workspace"), env: {} }).then(
				() => assert.fail("the bind must be refused"),
				(error) => [error.message, error.detail],
			);
		const reason = "dure_claude_sdk_host_remote_runtime_provision_no_room";
		assert.deepEqual(await refusal(), [reason, undefined]);
		failure.detail = "No room here.";
		assert.deepEqual(await refusal(), [reason, "No room here."]);
	} finally {
		await server.close();
	}
});

test("only controllers that opt in receive compaction edges, outside replay", async () => {
	const boundary = createBoundary();
	let announce;
	const server = await startSharedClaudeSdkHostServer({
		...boundary,
		hostGeneration,
		createQuery(options) {
			announce = options.onCompaction;
			return createQueryFactory()(options);
		},
	});
	let socket;
	try {
		const { client } = await connection(boundary.endpoint, "old-backend");
		await client.bind({
			identity: queryIdentity,
			cwd: path.resolve("/workspace/server-test"),
			env: { CLAUDE_CONFIG_DIR: "/credentials/server-test" },
		});
		announce(123);
		announce(null);
		assert.equal((await client.replay(queryIdentity, 0)).latestSequence, 1);
		await client.detach();
		const decoder = new HostFrameDecoder();
		const frames = [];
		socket = net.createConnection(boundary.endpoint);
		socket.on("data", (bytes) => frames.push(...decoder.push(bytes)));
		await once(socket, "connect");
		socket.write(encodeHostFrame({
			kind: "attach", capability, hostGeneration, clientGeneration: "new-backend",
			requestSequence: 1, compactionEvents: true,
		}));
		await waitForCondition(() => frames.length > 0);
		assert.equal(frames[0].ok, true);
		announce(456);
		announce(null);
		await waitForCondition(() => frames.length === 3);
		assert.deepEqual(frames.slice(1).map((f) => [f.kind, f.identity, f.compactingSinceMs]),
			[["compaction", queryIdentity, 456], ["compaction", queryIdentity, null]]);
	} finally {
		socket?.destroy();
		await server.close();
		fs.rmSync(boundary.root, { force: true, recursive: true });
	}
});

test("owner-only host survives detach and reconnects with uncommitted replay", async () => {
	const boundary = createBoundary();
	const server = await startSharedClaudeSdkHostServer({
		...boundary,
		createQuery: createQueryFactory(),
		hostGeneration,
	});
	try {
		assert.equal(fs.existsSync(boundary.capabilityFile), false);
		if (!windows) assert.equal(fs.lstatSync(boundary.endpoint).mode & 0o077, 0);
		const { client: first, snapshot } = await connection(
			boundary.endpoint,
			"client-server-test-1",
		);
		assert.deepEqual(snapshot.queries, []);
		const pushed = [];
		first.onEvent(() => {
			throw new Error("observer_failure");
		});
		first.onEvent((value) => pushed.push(value));
		await first.bind({
			identity: queryIdentity,
			cwd: path.resolve("/workspace/server-test"),
			env: { CLAUDE_CONFIG_DIR: "/credentials/server-test" },
		});
		await first.startTurn(queryIdentity, {
			clientMessageId: "message-server-test-1",
			input: "persist",
		});
		await waitForCondition(() => pushed.length === 4);
		assert.deepEqual(
			pushed.map(({ event }) => [event.sequence, event.kind]),
			[
				[1, "initialized"],
				[2, "user_message_accepted"],
				[3, "assistant_delta"],
				[4, "turn_completed"],
			],
		);
		await first.ack(queryIdentity, 2);
		await first.detach();
		assert.equal(server.host.queryCount, 1);

		const { client: second, snapshot: reattached } = await connection(
			boundary.endpoint,
			"client-server-test-2",
			{ [queryIdentity.runtimeGeneration]: 2 },
		);
		assert.equal(reattached.queries.length, 1);
		assert.deepEqual(reattached.queries[0].replay.events, []);
		assert.equal(reattached.queries[0].replay.hasMore, true);
		const replayed = await second.replay(queryIdentity, 2);
		assert.deepEqual(
			replayed.events.map(({ sequence, kind }) => [sequence, kind]),
			[
				[3, "assistant_delta"],
				[4, "turn_completed"],
			],
		);
		await second.ack(queryIdentity, 4);
		assert.deepEqual((await second.replay(queryIdentity, 4)).events, []);
		assert.equal((await second.beginDrain()).affected.length, 1);
		await second.closeQuery(queryIdentity);
		await assert.rejects(
			second.shutdown(),
			/dure_claude_sdk_host_remote_shutdown_not_drained/u,
		);
		await second.ack(queryIdentity, (await second.replay(queryIdentity, 4)).latestSequence);
		assert.equal(server.host.state, "drained");
		await second.shutdown();
		await server.closed;
		assert.equal(fs.existsSync(boundary.endpoint), false);
	} finally {
		await server.close();
		fs.rmSync(boundary.root, { force: true, recursive: true });
	}
});

test("DCH1 carries a fresh Query replay base without reseeding an existing Query", async () => {
	const boundary = createBoundary();
	const server = await startSharedClaudeSdkHostServer({
		...boundary,
		createQuery: createQueryFactory(),
		hostGeneration,
	});
	try {
		const { client } = await connection(boundary.endpoint, "client-server-replay-base-1");
		const prepared = {
			identity: queryIdentity,
			cwd: path.resolve("/workspace/server-replay-base"),
			env: { CLAUDE_CONFIG_DIR: "/credentials/server-replay-base" },
		};
		const receipt = await client.bind(prepared, { replayBase: 41 });
		assert.deepEqual(
			(await client.replay(queryIdentity, 41)).events.map(({ sequence, kind }) => [
				sequence,
				kind,
			]),
			[[42, "initialized"]],
		);
		assert.deepEqual(await client.bind(prepared, { replayBase: 99 }), receipt);
		assert.equal((await client.replay(queryIdentity, 41)).latestSequence, 42);
		await client.detach();
	} finally {
		await server.close();
		fs.rmSync(boundary.root, { force: true, recursive: true });
	}
});

test("DCH1 carries a pick of a Query's model and effort and lists who takes one", async () => {
	const taken = [];
	let answerSlow;
	const slowAnswered = new Promise((resolve) => {
		answerSlow = resolve;
	});
	const boundary = createBoundary();
	const server = await startSharedClaudeSdkHostServer({
		...boundary,
		createQuery: async (options) => ({
			...(await createQueryFactory()(options)),
			async takeTurnSettings(pick) {
				taken.push(pick);
				if (pick.model === "claude-slow-1") await slowAnswered;
			},
			takesTurnSettings: () => true,
		}),
		hostGeneration,
	});
	try {
		const { client } = await connection(boundary.endpoint, "client-server-turn-settings-1");
		await client.bind({
			identity: queryIdentity,
			cwd: path.resolve("/workspace/server-turn-settings"),
			env: { CLAUDE_CONFIG_DIR: "/credentials/server-turn-settings" },
			model: "claude-sonnet-4-6",
		});
		assert.equal((await client.snapshot()).queries[0].takesTurnSettings, true);
		const picked = { effort: "high", model: "claude-opus-4-6" };
		assert.deepEqual(await client.takeTurnSettings(queryIdentity, picked), picked);
		assert.deepEqual(taken, [picked]);
		await assert.rejects(
			client.takeTurnSettings(queryIdentity, { effort: "high" }),
			/turn_settings_unsupported/u,
		);
		// A session that is slow to answer holds up no request behind its pick.
		const slow = client.takeTurnSettings(queryIdentity, { effort: "high", model: "claude-slow-1" });
		let heldUp;
		const snapshot = await Promise.race([
			client.snapshot(),
			new Promise((_, reject) => {
				heldUp = setTimeout(() => reject(new Error("the pick held up the snapshot")), 2_000);
			}),
		]);
		clearTimeout(heldUp);
		assert.equal(snapshot.queries.length, 1);
		answerSlow();
		assert.deepEqual(await slow, { effort: "high", model: "claude-slow-1" });
		await client.detach();
	} finally {
		await server.close();
		fs.rmSync(boundary.root, { force: true, recursive: true });
	}
});

test("DCH1 routes bounded interaction snapshots, answers, and idempotent interrupts", async () => {
	const boundary = createBoundary();
	let activeClientMessageId;
	let interruptCalls = 0;
	let pending = [];
	let resolveTurn;
	const server = await startSharedClaudeSdkHostServer({
		...boundary,
		hostGeneration,
		createQuery: async ({ emit, terminal }) => ({
			async answerInteraction(answer) {
				const request = pending.find(({ requestId }) => requestId === answer.requestId);
				if (!request) throw agentSdkError("interaction_stale");
				pending = [];
				emit("interaction_resolved", {
					clientMessageId: answer.clientMessageId,
					kind: answer.kind,
					outcome: answer.decision,
					requestId: answer.requestId,
				});
				resolveTurn({ stopReason: "end_turn" });
				return { outcome: answer.decision, requestId: answer.requestId };
			},
			async close() {
				terminal({ code: 0, signal: null });
			},
			async interruptTurn({ clientMessageId }) {
				assert.equal(clientMessageId, activeClientMessageId);
				interruptCalls += 1;
				resolveTurn({ stopReason: "interrupted" });
				return {
					cancelledMessageIds: [],
					receiptAvailable: true,
					stillQueuedMessageIds: [],
				};
			},
			async invalidate(reason) {
				terminal({ reason });
			},
			backgroundTaskCount() {
				return 0;
			},
			pendingInteractionCount() {
				return pending.length;
			},
			pendingInteractions() {
				return pending;
			},
			startTurn({ clientMessageId, input }) {
				activeClientMessageId = clientMessageId;
				if (input === "permission") {
					pending = [
						{
							clientMessageId,
							input: { path: "/workspace/server-interaction.txt" },
							kind: "permission",
							requestId: "server-interaction-request-1",
							toolName: "Read",
							toolUseId: "server-tool-use-1",
						},
					];
					emit("interaction_requested", pending[0]);
				}
				return new Promise((resolve) => {
					resolveTurn = resolve;
				});
			},
		}),
	});
	try {
		const { client } = await connection(boundary.endpoint, "client-server-interactions-1");
		await client.bind({
			identity: queryIdentity,
			cwd: path.resolve("/workspace/server-interactions"),
			env: { CLAUDE_CONFIG_DIR: "/credentials/server-interactions" },
		});
		await client.startTurn(queryIdentity, {
			clientMessageId: "message-server-interactions-1",
			input: "permission",
		});
		await waitForCondition(
			async () => (await client.pendingInteractions(queryIdentity)).length === 1,
		);
		assert.equal((await client.snapshot()).queries[0].pendingInteractionCount, 1);
		const pendingSnapshot = await client.pendingSnapshot(queryIdentity);
		assert.equal(
			pendingSnapshot.observedThroughSequence,
			(await client.replay(queryIdentity, 0)).latestSequence,
		);
		assert.equal(pendingSnapshot.requests.length, 1);
		const request = pendingSnapshot.requests[0];
		await client.answerInteraction(queryIdentity, {
			clientMessageId: request.clientMessageId,
			decision: "allow",
			kind: request.kind,
			requestId: request.requestId,
		});
		await assert.rejects(
			client.answerInteraction(queryIdentity, {
				clientMessageId: request.clientMessageId,
				decision: "allow",
				kind: request.kind,
				requestId: request.requestId,
			}),
			/dure_claude_sdk_host_remote_interaction_stale/u,
		);
		await waitForCondition(async () =>
			(await client.snapshot()).queries.every(({ state }) => state === "waiting_for_input"),
		);
		assert.deepEqual(await client.pendingInteractions(queryIdentity), []);
		const resolvedSnapshot = await client.pendingSnapshot(queryIdentity);
		assert.deepEqual(resolvedSnapshot.requests, []);
		assert.equal(
			resolvedSnapshot.observedThroughSequence,
			(await client.replay(queryIdentity, 0)).latestSequence,
		);

		await client.startTurn(queryIdentity, {
			clientMessageId: "message-server-interrupt-1",
			input: "interrupt",
		});
		const interrupt = {
			clientMessageId: "message-server-interrupt-1",
			interruptRequestId: "server-interrupt-request-1",
		};
		const firstReceipt = await client.interruptTurn(queryIdentity, interrupt);
		assert.deepEqual(await client.interruptTurn(queryIdentity, interrupt), firstReceipt);
		assert.equal(interruptCalls, 1);
		await waitForCondition(async () =>
			(await client.snapshot()).queries.every(({ state }) => state === "waiting_for_input"),
		);
		await client.beginDrain();
		await client.closeQuery(queryIdentity);
		await client.ack(queryIdentity, (await client.replay(queryIdentity, 0)).latestSequence);
		await client.shutdown();
		await server.closed;
	} finally {
		await server.close();
		fs.rmSync(boundary.root, { force: true, recursive: true });
	}
});

test("DCH1 reconnect and replay ACK retain a pending interrupt's successor fence", async () => {
	const boundary = createBoundary();
	const turn = Promise.withResolvers();
	const interruption = Promise.withResolvers();
	const entered = Promise.withResolvers();
	const started = [];
	let interruptCalls = 0;
	const server = await startSharedClaudeSdkHostServer({
		...boundary,
		hostGeneration,
		createQuery: async ({ terminal }) => ({
			...passiveInteractionControls(),
			startTurn({ clientMessageId }) {
				started.push(clientMessageId);
				return clientMessageId === "turn-a"
					? turn.promise
					: Promise.resolve(null);
			},
			interruptTurn() {
				interruptCalls += 1;
				entered.resolve();
				return interruption.promise;
			},
			async close() {
				terminal({ code: 0, signal: null });
			},
			async invalidate(reason) {
				terminal({ reason });
			},
		}),
	});
	const receipt = {
		cancelledMessageIds: [],
		receiptAvailable: true,
		stillQueuedMessageIds: [],
	};
	try {
		const { client: first } = await connection(
			boundary.endpoint,
			"client-interrupt-first",
		);
		await first.bind({
			identity: queryIdentity,
			cwd: path.resolve("/workspace/interrupt"),
			env: {},
		});
		await first.startTurn(queryIdentity, {
			clientMessageId: "turn-a",
			input: "A",
		});
		const request = {
			clientMessageId: "turn-a",
			interruptRequestId: "interrupt-a",
		};
		const lostResponse = assert.rejects(
			first.interruptTurn(queryIdentity, request),
			/transport_closed/u,
		);
		await entered.promise;
		turn.resolve(null);
		await waitForCondition(
			() => server.host.snapshot().queries[0].state === "waiting_for_input",
		);
		await first.detach();
		await lostResponse;
		const { client: second } = await connection(
			boundary.endpoint,
			"client-interrupt-second",
		);
		const replay = await second.replay(queryIdentity, 0);
		await second.ack(queryIdentity, replay.latestSequence);
		await assert.rejects(
			second.startTurn(queryIdentity, {
				clientMessageId: "turn-b",
				input: "B",
			}),
			/query_busy/u,
		);
		await assert.rejects(
			second.steerTurn(queryIdentity, {
				clientMessageId: "steer-b",
				input: "B",
			}),
			/query_busy/u,
		);
		await assert.rejects(
			second.interruptTurn(queryIdentity, {
				...request,
				interruptRequestId: "conflict",
			}),
			/turn_interrupt_conflict/u,
		);
		const retry = second.interruptTurn(queryIdentity, request);
		interruption.resolve(receipt);
		assert.equal((await retry).clientMessageId, "turn-a");
		assert.equal(interruptCalls, 1);
		assert.deepEqual(started, ["turn-a"]);
		await second.startTurn(queryIdentity, {
			clientMessageId: "turn-b",
			input: "B",
		});
		await waitForCondition(
			async () =>
				(await second.snapshot()).queries[0].state === "waiting_for_input",
		);
		assert.deepEqual(started, ["turn-a", "turn-b"]);
		await second.closeQuery(queryIdentity);
		await second.detach();
	} finally {
		turn.resolve(null);
		interruption.resolve(receipt);
		await server.close();
		fs.rmSync(boundary.root, { force: true, recursive: true });
	}
});

test("a cold production host accepts its controller before a Query needs a runtime download", async (context) => {
	const boundary = createBoundary();
	const runtimeRoot = path.join(boundary.root, "claude-runtime");
	fs.mkdirSync(runtimeRoot, { mode: 0o700 });
	const download = context.mock.method(globalThis, "fetch", async () => {
		throw new Error("offline QA download");
	});
	let production;
	try {
		production = await startProductionSharedClaudeSdkHost({
			...boundary,
			hostGeneration,
			runtimeRoot,
		});
		const { client, snapshot } = await connection(
			boundary.endpoint,
			"client-cold-host",
		);
		assert.deepEqual(snapshot.queries, []);
		assert.equal(download.mock.callCount(), 0);
		assert.equal(production.runtime, null);
		await assert.rejects(
			client.bind({
				identity: queryIdentity,
				cwd: boundary.root,
				env: { HOME: boundary.root, PATH: process.env.PATH },
			}),
			/download_failed/u,
		);
		assert.equal(download.mock.callCount(), 1);
		assert.deepEqual((await client.snapshot()).queries, []);
		assert.equal(production.runtime, null);
		await client.beginDrain();
		await client.shutdown();
		await production.server.closed;
	} finally {
		await production?.server.close();
		fs.rmSync(boundary.root, { force: true, recursive: true });
	}
});

test("the production entrypoint publishes host.json and accepts its first attach", { timeout: 30_000 }, async () => {
	const boundary = createBoundary();
	const marker = path.join(boundary.root, "host.json");
	const host = spawn(process.execPath, [
		fileURLToPath(new URL("./shared-sdk-host-entrypoint.mjs", import.meta.url)),
		"--capability-file", boundary.capabilityFile,
		"--endpoint", boundary.endpoint,
		"--host-generation", hostGeneration,
		"--state-dir", boundary.root,
	], { stdio: ["ignore", "ignore", "pipe"] });
	let stderr = "";
	host.stderr.on("data", (chunk) => { stderr += chunk; });
	const exited = once(host, "exit");
	try {
		while (!fs.existsSync(marker)) {
			assert.equal(host.exitCode, null, stderr);
			await new Promise((resolve) => setTimeout(resolve, 10));
		}
		const { client, snapshot } = await connection(boundary.endpoint, "client-entrypoint");
		assert.deepEqual(snapshot.queries, []);
		const { fixture, hostGeneration: published } = JSON.parse(fs.readFileSync(marker, "utf8"));
		assert.deepEqual({ fixture, published }, { fixture: false, published: hostGeneration });
		await client.beginDrain();
		await client.shutdown();
		assert.deepEqual(await exited, [0, null], stderr);
		assert.equal(fs.existsSync(marker), false);
	} finally {
		if (host.exitCode === null && host.signalCode === null) host.kill("SIGKILL");
		await exited;
		fs.rmSync(boundary.root, { force: true, recursive: true });
	}
});

test("the production host imports the pinned SDK once and stays process-lazy before bind", async () => {
	const { claudeCodeVersion: CLAUDE_CODE_VERSION, sdkVersion: SDK_VERSION } =
		await loadPinnedClaudeSdk();
	const boundary = createBoundary();
	const runtimeRoot = path.join(boundary.root, "claude-runtime");
	await installFixture({
		claudeCodeVersion: CLAUDE_CODE_VERSION,
		runtimeRoot,
		sdkVersion: SDK_VERSION,
		sourceExecutable: fileURLToPath(
			new URL("../../tests/fixtures/fake-claude-agent-sdk-cli.mjs", import.meta.url),
		),
		target: claudeRuntimeTarget(),
	});
	const production = await startProductionSharedClaudeSdkHost({
		...boundary,
		hostGeneration,
		runtimeRoot,
	});
	const { sdk, server } = production;
	try {
		assert.equal(sdk.sdkVersion, SDK_VERSION);
		assert.equal(sdk.claudeCodeVersion, CLAUDE_CODE_VERSION);
		assert.equal(production.runtime, null);
		assert.equal(server.host.queryCount, 0);
		const { client, snapshot } = await connection(
			boundary.endpoint,
			"client-production-host-test-1",
		);
		assert.deepEqual(snapshot.queries, []);
		await assert.rejects(client.bind({
			identity: queryIdentity,
			cwd: boundary.root,
			env: { HOME: boundary.root, PATH: process.env.PATH },
		}), /process_binding_required/u);
		assert.equal(production.runtime.sdkVersion, SDK_VERSION);
		assert.equal(production.runtime.claudeCodeVersion, CLAUDE_CODE_VERSION);
		assert.deepEqual((await client.beginDrain()).affected, []);
		await client.shutdown();
		await server.closed;
	} finally {
		await server.close();
		fs.rmSync(boundary.root, { force: true, recursive: true });
	}
});

test("a chat that waits to start doesn't hold up the other chats of its connection", async () => {
	const boundary = createBoundary();
	const program = Promise.withResolvers();
	const ready = createQueryFactory();
	const server = await startSharedClaudeSdkHostServer({
		...boundary,
		hostGeneration,
		async createQuery(context) {
			if (context.binding.identity.relayId === "relay-waits") await program.promise;
			return ready(context);
		},
	});
	try {
		const { client } = await connection(boundary.endpoint, "client-waiting-bind");
		const chat = { cwd: boundary.root, env: {} };
		await client.bind({ ...chat, identity: queryIdentity });
		const waiting = {
			queryEpoch: "query-waits",
			relayId: "relay-waits",
			runtimeGeneration: "runtime-waits",
		};
		let started = false;
		const start = client.bind({ ...chat, identity: waiting }).then((receipt) => {
			started = true;
			return receipt;
		});

		let answer;
		client.onEvent(({ event, identity }) => {
			if (identity.relayId === queryIdentity.relayId && event.kind === "assistant_delta") {
				answer = event.payload.text;
			}
		});
		const turn = client.startTurn(queryIdentity, { clientMessageId: "turn-open", input: "go on" });
		await waitForCondition(() => answer === "GO ON");
		await turn;
		assert.equal(started, false);

		program.resolve();
		assert.deepEqual((await start).identity, waiting);
		await client.closeQuery(waiting);
		await client.closeQuery(queryIdentity);
		await client.detach();
	} finally {
		program.resolve();
		await server.close();
		fs.rmSync(boundary.root, { force: true, recursive: true });
	}
});

/** A production host over an installed fake Claude. `start` starts a chat and says
 * why it was refused, or null once its program passed the check: the relay it is
 * to run in hangs up, so it goes no further. */
async function productionHostWithClaude(context) {
	const boundary = createBoundary();
	const runtimeRoot = path.join(boundary.root, "claude-runtime");
	const { claudeCodeVersion, sdkVersion } = await loadPinnedClaudeSdk();
	const install = () =>
		installFixture({
			claudeCodeVersion,
			runtimeRoot,
			sdkVersion,
			sourceExecutable: fileURLToPath(
				new URL("../../tests/fixtures/fake-claude-agent-sdk-cli.mjs", import.meta.url),
			),
			target: claudeRuntimeTarget(),
		});
	const { executablePath } = await install();
	const relayEndpoint = fixtureEndpoint(boundary.root, "relay.sock");
	const relay = net.createServer((socket) => socket.destroy()).listen(relayEndpoint);
	await once(relay, "listening");
	setPrivateMode(relayEndpoint, 0o600);
	const production = await startProductionSharedClaudeSdkHost({
		...boundary,
		hostGeneration,
		runtimeRoot,
	});
	context.after(async () => {
		await production.server.close();
		relay.close();
		fs.rmSync(boundary.root, { force: true, recursive: true });
	});
	const { client } = await connection(boundary.endpoint, "client-program-check");
	let chats = 0;
	const start = async () => {
		chats += 1;
		const error = await client
			.bind({
				identity: {
					queryEpoch: `query-${chats}`,
					relayId: `relay-${chats}`,
					runtimeGeneration: `runtime-${chats}`,
				},
				cwd: boundary.root,
				env: { HOME: boundary.root, PATH: process.env.PATH },
				process: {
					args: [],
					command: executablePath,
					relayCapability: "relay-capability-0123456789",
					relayEndpoint,
				},
			})
			.then(
				() => assert.fail("a relay that hangs up runs no chat"),
				(refused) => refused,
			);
		return /failed_to_spawn_claude_code_process/u.test(error.message) ? null : error;
	};
	return { executablePath, folder: path.dirname(executablePath), install, production, start };
}

function touch(executablePath) {
	const link = `${executablePath}.link`;
	fs.linkSync(executablePath, link);
	fs.unlinkSync(link);
}

test("chats go on starting after the program's file was touched, hashed once for all that wait", async (context) => {
	const { executablePath, production, start } = await productionHostWithClaude(context);
	assert.equal(await start(), null);
	const before = production.runtime.executableIdentity;

	touch(executablePath);
	const open = context.mock.method(fs.promises, "open");
	const hashed = () =>
		open.mock.calls.filter(({ arguments: [target] }) => target === executablePath).length;
	assert.deepEqual(await Promise.all([start(), start(), start()]), [null, null, null]);
	assert.equal(hashed(), 1);
	const after = production.runtime.executableIdentity;
	assert.notDeepEqual(
		[after.changedSeconds, after.changedNanoseconds],
		[before.changedSeconds, before.changedNanoseconds],
	);
	assert.deepEqual(
		{ ...after, changedNanoseconds: null, changedSeconds: null },
		{ ...before, changedNanoseconds: null, changedSeconds: null },
	);

	assert.equal(await start(), null);
	assert.equal(hashed(), 1, "an untouched file is not hashed again");
});

test("a chat is refused while another link to the program exists, and not told that it was changed", async (context) => {
	const { executablePath, start } = await productionHostWithClaude(context);
	assert.equal(await start(), null);
	const link = `${executablePath}.link`;
	fs.linkSync(executablePath, link);
	const refused = await start();
	assert.match(refused.message, /runtime_executable_unsafe$/u);
	assert.doesNotMatch(refused.detail, /changed|Delete/u);
	fs.unlinkSync(link);
	assert.equal(await start(), null);
});

test("a program with other contents is refused in words until a valid one is there", async (context) => {
	const { executablePath, folder, install, start } = await productionHostWithClaude(context);
	const download = context.mock.method(globalThis, "fetch", async () => {
		throw new Error("offline");
	});
	assert.equal(await start(), null);

	// The same file, size and modification time, with other contents.
	const { atime, mtime, size } = fs.statSync(executablePath);
	const contents = fs.readFileSync(executablePath);
	contents[contents.length - 2] ^= 1;
	setPrivateMode(executablePath, 0o700);
	fs.writeFileSync(executablePath, contents);
	fs.utimesSync(executablePath, atime, mtime);
	setPrivateMode(executablePath, 0o500);
	assert.equal(fs.statSync(executablePath).size, size);
	for (let attempt = 0; attempt < 2; attempt += 1) {
		const refused = await start();
		assert.match(refused.message, /runtime_executable_digest_mismatch$/u);
		assert.equal(
			refused.detail,
			`Claude's program was changed after Dure installed it, so Dure doesn't run it. Delete the folder ${folder} on this host and start the chat again: Dure then downloads the program again.`,
		);
	}
	assert.equal(download.mock.callCount(), 0);

	// What the sentence asks for: without the folder, the program is downloaded.
	fs.rmSync(folder, { recursive: true });
	assert.match((await start()).message, /download_failed$/u);
	assert.equal(download.mock.callCount(), 1);

	await install();
	assert.equal(await start(), null);
});

test("host refuses a group-readable endpoint boundary before binding", { skip: unixMode }, async () => {
	const boundary = createBoundary();
	setPrivateMode(boundary.root, 0o750);
	try {
		await assert.rejects(
			startSharedClaudeSdkHostServer({
				...boundary,
				createQuery: createQueryFactory(),
				hostGeneration,
			}),
			/dure_claude_sdk_host_server_endpoint_parent_unsafe/u,
		);
		assert.equal(fs.existsSync(boundary.endpoint), false);
		assert.equal(fs.existsSync(boundary.capabilityFile), true);
	} finally {
		fs.rmSync(boundary.root, { force: true, recursive: true });
	}
});

test("host rejects an overlong socket path before consuming its capability", async () => {
	const boundary = createBoundary();
	boundary.endpoint = path.join(boundary.root, "s".repeat(100));
	try {
		await assert.rejects(
			startSharedClaudeSdkHostServer({
				...boundary,
				createQuery: createQueryFactory(),
				hostGeneration,
			}),
			windows
				? /dure_claude_sdk_host_server_endpoint_invalid/u
				: /dure_claude_sdk_host_server_endpoint_path_too_long/u,
		);
		assert.equal(fs.existsSync(boundary.capabilityFile), true);
	} finally {
		fs.rmSync(boundary.root, { force: true, recursive: true });
	}
});

test("supervisor shutdown invalidates live Queries before closing the endpoint", async () => {
	const boundary = createBoundary();
	const server = await startSharedClaudeSdkHostServer({
		...boundary,
		createQuery: createQueryFactory(),
		hostGeneration,
	});
	try {
		const { client } = await connection(boundary.endpoint, "client-server-shutdown-1");
		await client.bind({
			identity: queryIdentity,
			cwd: path.resolve("/workspace/server-shutdown"),
			env: { CLAUDE_CONFIG_DIR: "/credentials/server-shutdown" },
		});
		assert.equal(server.host.queryCount, 1);
		await server.close();
		assert.equal(server.host.state, "failed");
		assert.equal(server.host.queryCount, 0);
		assert.equal(fs.existsSync(boundary.endpoint), false);
	} finally {
		await server.close();
		fs.rmSync(boundary.root, { force: true, recursive: true });
	}
});

/** A controller in its own process: it binds `queryIdentity`, starts a turn,
 * says so on stdout, then stops reading, as a backend that hangs or dies in
 * the middle of an answer. */
function controllerProcess(endpoint) {
	const client = new URL("./shared-sdk-host-client.mjs", import.meta.url).href;
	const script = `
		const { connectSharedClaudeSdkHost } = await import(${JSON.stringify(client)});
		const { client } = await connectSharedClaudeSdkHost(${JSON.stringify({
			capability,
			clientGeneration: "client-server-killed",
			cursors: {},
			endpoint,
			hostGeneration,
		})});
		const identity = ${JSON.stringify(queryIdentity)};
		await client.bind({ identity, cwd: process.cwd(), env: {} });
		await client.startTurn(identity, { clientMessageId: "message-server-killed", input: "long" });
		process.stdout.write("streaming\\n");
		// Blocks without reading and without spinning.
		Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0);
	`;
	return spawn(process.execPath, ["--input-type=module", "-e", script], {
		stdio: ["ignore", "pipe", "inherit"],
	});
}

test("a controller killed while its turn streams detaches: the Host and its Query go on", { timeout: 30_000 }, async () => {
	const boundary = createBoundary();
	let streaming = true;
	let streamed = 0;
	const server = await startSharedClaudeSdkHostServer({
		...boundary,
		hostGeneration,
		createQuery: async ({ emit, terminal }) => ({
			...passiveInteractionControls(),
			async startTurn() {
				// A long answer: deltas until the test ends it.
				while (streaming) {
					emit("assistant_delta", { text: `w${++streamed} `.repeat(256) });
					await new Promise((resolve) => setTimeout(resolve, 1));
				}
				return { stopReason: "end_turn" };
			},
			async close() {
				terminal({ code: 0, signal: null });
			},
			async invalidate(reason) {
				terminal({ reason });
			},
		}),
	});
	let killed;
	try {
		killed = controllerProcess(boundary.endpoint);
		const started = await Promise.race([
			once(killed.stdout, "data").then(() => true),
			once(killed, "exit").then(() => false),
		]);
		assert.ok(started, "the controller bound its Query and started a turn");
		// The Host goes on sending while the controller reads nothing, so it
		// dies with frames unread: on Linux its connection then resets, which
		// ended the Host and every Query it ran (#2467).
		const before = streamed;
		await waitForCondition(() => streamed > before + 10);
		killed.kill("SIGKILL");
		await once(killed, "exit");
		const atKill = streamed;
		await waitForCondition(() => streamed > atKill + 20);

		assert.equal(server.host.queryCount, 1);
		const { client: next, snapshot } = await connection(
			boundary.endpoint,
			"client-server-after-kill",
		);
		assert.equal(snapshot.queries.length, 1);
		assert.equal(snapshot.queries[0].state, "running");
		// Two events (initialized, user_message_accepted) come before the
		// deltas, so the replay holds those streamed after the kill too.
		const replay = await next.replay(queryIdentity, 0);
		assert.ok(
			replay.latestSequence >= atKill + 22,
			"the Host recorded the answer going on after the controller died",
		);

		streaming = false;
		await waitForCondition(
			async () => (await next.snapshot()).queries[0].state === "waiting_for_input",
		);
		await next.beginDrain();
		await next.closeQuery(queryIdentity);
		await next.ack(queryIdentity, (await next.replay(queryIdentity, 0)).latestSequence);
		await next.shutdown();
		await server.closed;
	} finally {
		streaming = false;
		if (killed && killed.exitCode === null && killed.signalCode === null) killed.kill("SIGKILL");
		await server.close();
		fs.rmSync(boundary.root, { force: true, recursive: true });
	}
});

test("starting one long turn does not serialize another Query's control request", async () => {
	const boundary = createBoundary();
	const releases = [];
	let starts = 0;
	const server = await startSharedClaudeSdkHostServer({
		...boundary,
		hostGeneration,
		createQuery: async ({ terminal }) => ({
			...passiveInteractionControls(),
			startTurn() {
				starts += 1;
				return new Promise((resolve) => releases.push(resolve));
			},
			async close() {
				terminal({ code: 0, signal: null });
			},
			async invalidate(reason) {
				terminal({ reason });
			},
		}),
	});
	try {
		const { client } = await connection(boundary.endpoint, "client-server-concurrency-1");
		const identities = [
			queryIdentity,
			{
				relayId: "relay-server-test-2",
				queryEpoch: "query-server-test-2",
				runtimeGeneration: "runtime-server-test-2",
			},
		];
		for (const identity of identities) {
			await client.bind({
				identity,
				cwd: path.resolve("/workspace/server-concurrency"),
				env: { CLAUDE_CONFIG_DIR: "/credentials/server-concurrency" },
			});
		}
		for (let index = 0; index < identities.length; index += 1) {
			await Promise.race([
				client.startTurn(identities[index], {
					clientMessageId: `message-server-concurrency-${index}`,
					input: `turn-${index}`,
				}),
				new Promise((_, reject) =>
					setTimeout(() => reject(new Error("start_turn_response_blocked")), 100),
				),
			]);
		}
		await waitForCondition(() => starts === 2);
		for (const release of releases) release({ stopReason: "end_turn" });
		await waitForCondition(async () => {
			const snapshots = await client.snapshot();
			return snapshots.queries.every(({ state }) => state === "waiting_for_input");
		});
		await client.beginDrain();
		for (const identity of identities) {
			await client.closeQuery(identity);
			await client.ack(identity, (await client.replay(identity, 0)).latestSequence);
		}
		await client.shutdown();
		await server.closed;
	} finally {
		await server.close();
		fs.rmSync(boundary.root, { force: true, recursive: true });
	}
});
