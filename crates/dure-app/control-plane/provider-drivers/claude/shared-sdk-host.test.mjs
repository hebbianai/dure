import assert from "node:assert/strict";
import path from "node:path";
import test from "node:test";

import { fixtureEndpoint } from "../../tests/fixtures/claude-host-test.mjs";
import { MAX_HOST_FRAME_BYTES, encodeHostFrame } from "./sdk-host-protocol.mjs";
import { createSharedClaudeSdkHost } from "./shared-sdk-host.mjs";

function identity(index, generation = 1) {
	return Object.freeze({
		runtimeGeneration: `runtime-${index}-g${generation}`,
		queryEpoch: `query-${index}-g${generation}`,
		relayId: `relay-${index}-g${generation}`,
	});
}

function binding(index, generation = 1) {
	return {
		identity: identity(index, generation),
		cwd: path.resolve(`/workspace/${index}`),
		env: {
			CLAUDE_CONFIG_DIR: `/credentials/${index}`,
			DURE_QUERY_INDEX: String(index),
		},
	};
}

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

function fakeQueryFactory(observations = []) {
	return async ({ binding: prepared, emit, terminal }) => {
		observations.push({
			identity: prepared.identity,
			cwd: prepared.cwd,
			env: prepared.env,
			effort: prepared.effort,
			model: prepared.model,
			permissionMode: prepared.permissionMode,
		});
		let closed = false;
		return {
			...passiveInteractionControls(),
			async startTurn({ input }) {
				assert.equal(closed, false);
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

function attach(host, clientGeneration, cursors = {}) {
	return host.attach({
		hostGeneration: host.hostGeneration,
		clientGeneration,
		cursors,
	});
}

async function interruptionFixture(t, interruptFailure) {
	const turn = Promise.withResolvers();
	const started = Promise.withResolvers();
	const interruption = Promise.withResolvers();
	const interruptEntered = Promise.withResolvers();
	const calls = { interrupt: 0, start: [], steer: [] };
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-interrupt-successor",
		createQuery: async ({ terminal }) => ({
			...passiveInteractionControls(),
			startTurn({ clientMessageId }) {
				calls.start.push(clientMessageId);
				started.resolve();
				return clientMessageId === "turn-a"
					? turn.promise
					: Promise.resolve(null);
			},
			steerTurn({ clientMessageId }) {
				calls.steer.push(clientMessageId);
			},
			interruptTurn() {
				calls.interrupt += 1;
				interruptEntered.resolve();
				if (interruptFailure) return Promise.reject(interruptFailure);
				return interruption.promise;
			},
			async close() {
				terminal({ code: 0, signal: null });
			},
			async invalidate(reason) {
				terminal({ reason });
			},
		}),
		readHistory: async () => ({ items: [], status: "complete" }),
	});
	const prepared = binding(18);
	const first = attach(host, "client-interrupt-first");
	await first.bind(prepared);
	first.startTurn(prepared.identity, { clientMessageId: "turn-a", input: "A" });
	await started.promise;
	const request = {
		clientMessageId: "turn-a",
		interruptRequestId: "interrupt-a",
	};
	const receipt = {
		cancelledMessageIds: [],
		receiptAvailable: true,
		stillQueuedMessageIds: [],
	};
	t.after(async () => {
		interruption.resolve(receipt);
		turn.resolve(null);
		await host.closeQuery(prepared.identity);
	});
	return {
		host,
		prepared,
		first,
		request,
		receipt,
		calls,
		turn,
		interruption,
		interruptEntered,
	};
}

test("pending interrupt survives result ACK and reconnect before admitting successor input", async (t) => {
	const f = await interruptionFixture(t);
	const pending = f.first.interruptTurn(f.prepared.identity, f.request);
	await f.interruptEntered.promise;
	assert.throws(
		() =>
			f.first.steerTurn(f.prepared.identity, {
				clientMessageId: "steer-b",
				input: "B",
			}),
		/query_busy/u,
	);
	f.turn.resolve(null);
	const completed = await waitForReplay(
		f.first,
		f.prepared.identity,
		({ events }) => events.some(({ kind }) => kind === "turn_completed"),
	);
	f.first.ack(f.prepared.identity, completed.latestSequence);
	f.first.detach();
	const second = attach(f.host, "client-interrupt-reconnected");
	assert.throws(
		() =>
			second.startTurn(f.prepared.identity, {
				clientMessageId: "turn-b",
				input: "B",
			}),
		/query_busy/u,
	);
	assert.throws(
		() =>
			second.steerTurn(f.prepared.identity, {
				clientMessageId: "steer-b",
				input: "B",
			}),
		/query_busy/u,
	);
	const replay = second.interruptTurn(f.prepared.identity, f.request);
	await assert.rejects(
		second.interruptTurn(f.prepared.identity, {
			...f.request,
			interruptRequestId: "interrupt-conflict",
		}),
		/turn_interrupt_conflict/u,
	);
	assert.deepEqual(f.calls, { interrupt: 1, start: ["turn-a"], steer: [] });
	f.interruption.resolve(f.receipt);
	assert.deepEqual(await replay, await pending);
	assert.deepEqual(
		await second.interruptTurn(f.prepared.identity, f.request),
		await pending,
	);
	second.startTurn(f.prepared.identity, {
		clientMessageId: "turn-b",
		input: "B",
	});
	const successor = await waitForReplay(
		second,
		f.prepared.identity,
		({ events }) =>
			events.some(
				({ kind, payload }) =>
					kind === "turn_completed" && payload.clientMessageId === "turn-b",
			),
	);
	second.ack(f.prepared.identity, successor.latestSequence);
	await assert.rejects(
		second.interruptTurn(f.prepared.identity, f.request),
		/stale_turn_identity/u,
	);
	assert.deepEqual(f.calls.start, ["turn-a", "turn-b"]);
	second.detach();
});

test("uncertain interrupt failure keeps input fenced through ACK and reconnect while exact close works", async (t) => {
	const f = await interruptionFixture(t);
	const pending = f.first.interruptTurn(f.prepared.identity, f.request);
	const failure = assert.rejects(pending, /interrupt_response_lost/u);
	await f.interruptEntered.promise;
	f.turn.resolve(null);
	const completed = await waitForReplay(
		f.first,
		f.prepared.identity,
		({ events }) => events.some(({ kind }) => kind === "turn_completed"),
	);
	f.first.ack(f.prepared.identity, completed.latestSequence);
	f.interruption.reject(new Error("interrupt_response_lost"));
	await failure;
	f.first.detach();
	const second = attach(f.host, "client-interrupt-uncertain");
	assert.throws(
		() =>
			second.startTurn(f.prepared.identity, {
				clientMessageId: "turn-b",
				input: "B",
			}),
		/query_busy/u,
	);
	assert.throws(
		() =>
			second.steerTurn(f.prepared.identity, {
				clientMessageId: "steer-b",
				input: "B",
			}),
		/query_busy/u,
	);
	await assert.rejects(
		second.interruptTurn(f.prepared.identity, f.request),
		/interrupt_response_lost/u,
	);
	await assert.rejects(
		second.interruptTurn(f.prepared.identity, {
			...f.request,
			interruptRequestId: "interrupt-conflict",
		}),
		/turn_interrupt_conflict/u,
	);
	const other = binding(19);
	await second.bind(other);
	second.startTurn(other.identity, {
		clientMessageId: "unrelated-turn",
		input: "Other Query",
	});
	await waitForReplay(second, other.identity, ({ events }) =>
		events.some(({ kind }) => kind === "turn_completed"),
	);
	await second.closeQuery(f.prepared.identity);
	await assert.rejects(
		second.interruptTurn(f.prepared.identity, f.request),
		/query_exited/u,
	);
	assert.equal(f.calls.interrupt, 1);
	assert.deepEqual(f.calls.start, ["turn-a", "unrelated-turn"]);
	await second.closeQuery(other.identity);
	second.detach();
});

test("a proven pre-effect stale interrupt refuses without poisoning successor admission", async (t) => {
	const f = await interruptionFixture(t, agentSdkError("stale_turn_identity"));
	await assert.rejects(
		f.first.interruptTurn(f.prepared.identity, f.request),
		/stale_turn_identity/u,
	);
	f.turn.resolve(null);
	await waitForReplay(f.first, f.prepared.identity, ({ events }) =>
		events.some(({ kind }) => kind === "turn_completed"),
	);
	f.first.startTurn(f.prepared.identity, {
		clientMessageId: "turn-b",
		input: "B",
	});
	await waitForReplay(f.first, f.prepared.identity, ({ events }) =>
		events.some(
			({ kind, payload }) =>
				kind === "turn_completed" && payload.clientMessageId === "turn-b",
		),
	);
	assert.equal(f.calls.interrupt, 1);
	f.first.detach();
});

async function waitForReplay(client, queryIdentity, predicate) {
	const deadline = Date.now() + 1_000;
	while (Date.now() < deadline) {
		const replay = client.replay(queryIdentity, 0);
		if (predicate(replay)) return replay;
		await new Promise((resolve) => setTimeout(resolve, 1));
	}
	throw new Error("shared_sdk_host_replay_timeout");
}

async function retireAndAck(client, prepared, allowedTarget = null) {
	const retired = await client.retireQueryIfIdle(prepared.identity, { allowedTarget });
	assert.equal(retired.outcome, "retired");
	assert.equal(retired.replayCommitted, false);
	const replay = client.replay(prepared.identity, 0);
	client.ack(prepared.identity, replay.latestSequence);
	const committed = client.queryRetirementStatus(prepared.identity);
	assert.equal(committed.outcome, "already_retired");
	assert.equal(committed.replayCommitted, true);
	return committed.authority;
}

test("each query receives its own conversation instructions", async () => {
	const received = [];
	const factory = fakeQueryFactory();
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-instructions-1",
		createQuery: async (options) => {
			received.push(options.binding.instructions);
			return factory(options);
		},
		readHistory: async () => ({ items: [], status: "complete" }),
	});
	const client = attach(host, "client-instructions-1");
	for (const index of [1, 2]) {
		await client.bind({ ...binding(index), instructions: `Dure agent ID: agent-${index}` });
	}
	assert.deepEqual(received, ["Dure agent ID: agent-1", "Dure agent ID: agent-2"]);
	await assert.rejects(
		client.bind({ ...binding(1), instructions: "Dure agent ID: agent-2" }),
		/dure_claude_sdk_host_runtime_generation_conflict/u,
	);
	client.detach();
});

test("a chat starts with the variables Windows itself sets", async () => {
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-environment",
		createQuery: fakeQueryFactory(),
	});
	const client = attach(host, "client-environment");
	const env = { ...binding(1).env, "PROGRAMFILES(X86)": "C:\\Program Files (x86)" };
	const bound = client.bind({ ...binding(1), env });
	if (process.platform === "win32") await bound;
	else await assert.rejects(bound, /environment_invalid/u);
	client.detach();
});

test("binding paths cannot depend on the current drive", async () => {
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-drive",
		createQuery: fakeQueryFactory(),
	});
	const client = attach(host, "client-drive");
	const relative = "\\folder";
	await assert.rejects(client.bind({ ...binding(1), cwd: relative }), /cwd_invalid/u);
	await assert.rejects(client.bind({ ...binding(1), autoMemoryDirectory: relative }), /memory_directory_invalid/u);
	await assert.rejects(client.bind({
		...binding(1),
		process: {
			command: relative,
			args: [],
			relayEndpoint: fixtureEndpoint(process.cwd(), "relay.sock"),
			relayCapability: "relay-capability-0123456789",
		},
	}), /process_binding_invalid/u);
	client.detach();
});

test("memory directory survives host binding and is fenced by the query identity", async () => {
	const received = [];
	const factory = fakeQueryFactory();
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-memory-1",
		createQuery: async (options) => { received.push(options.binding.autoMemoryDirectory); return factory(options); },
		readHistory: async () => ({ items: [], status: "complete" }),
	});
	const client = attach(host, "client-memory-1");
	const memory = path.resolve("/memory/account/project");
	await client.bind({ ...binding(1), autoMemoryDirectory: memory });
	assert.deepEqual(received, [memory]);
	await assert.rejects(
		client.bind({ ...binding(1), autoMemoryDirectory: path.resolve("/memory/another/project") }),
		/runtime_generation_conflict/u,
	);
	for (const autoMemoryDirectory of ["relative", "~/relative", "bad\0path", 12]) {
		await assert.rejects(client.bind({ ...binding(2), autoMemoryDirectory }), /memory_directory_invalid/u);
	}
	client.detach();
});

test("launch feature settings survive host binding and are fenced by the query identity", async () => {
	const received = [];
	const factory = fakeQueryFactory();
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-launch-settings-1",
		createQuery: async (options) => {
			received.push(options.binding.launchSettings);
			return factory(options);
		},
		readHistory: async () => ({ items: [], status: "complete" }),
	});
	const client = attach(host, "client-launch-settings-1");
	const codeMode = { env: { CLAUDE_CODE_EXPERIMENTAL_CODE_MODE: "1" } };
	await client.bind({ ...binding(1), launchSettings: codeMode });
	assert.deepEqual(
		received.map((settings) => ({ env: { ...settings.env } })),
		[codeMode],
	);
	await client.bind({ ...binding(1), launchSettings: codeMode });
	await assert.rejects(
		client.bind({ ...binding(1), launchSettings: { env: { CLAUDE_CODE_EXPERIMENTAL_CODE_MODE: "0" } } }),
		/runtime_generation_conflict/u,
	);
	for (const launchSettings of [
		"invalid",
		[],
		{ other: true },
		{ env: "invalid" },
		{ env: { "1BAD": "1" } },
		{ env: { GOOD: "bad\0val" } },
		{ env: { CLAUDE_CODE_ENTRYPOINT: "cli" } },
		{ env: { DISABLE_AUTOUPDATER: "0" } },
	]) {
		await assert.rejects(
			client.bind({ ...binding(2), launchSettings }),
			/launch_settings_invalid/u,
		);
	}
	client.detach();
});

test("private history pages never advance live replay and release idempotently", async () => {
	const items = Array.from({ length: 70 }, (_, index) => ({
		body: { markdown: `history ${index}`, role: "assistant", type: "message" },
		createdAtMs: index,
		providerMessageId: `provider-message-${index}`,
		sourceId: `source-${index}:message:0`,
	}));
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-history-pages-1",
		createQuery: fakeQueryFactory(),
		readHistory: async () => ({ items, status: "complete" }),
	});
	const client = attach(host, "client-history-pages-1");
	const prepared = {
		...binding(500),
		providerSessionId: "session-history-500",
	};
	await client.bind(prepared);
	assert.equal(client.replay(prepared.identity, 0).latestSequence, 1);
	const first = client.historyPage(prepared.identity, 0);
	const second = client.historyPage(prepared.identity, first.nextOffset);
	assert.equal(first.offset, 0);
	assert.equal(first.hasMore, true);
	assert.equal(second.hasMore, false);
	assert.equal(first.items.length + second.items.length, items.length);
	assert.equal(second.nextOffset, items.length);
	assert.equal(client.replay(prepared.identity, 0).latestSequence, 1);
	assert.deepEqual(client.ackHistory(prepared.identity), { released: true });
	assert.deepEqual(client.ackHistory(prepared.identity), { released: true });
	assert.throws(
		() => client.historyPage(prepared.identity, 0),
		/dure_claude_sdk_host_history_page_released/u,
	);
	client.detach();
});

function releaseAndConfirm(client, authority) {
	const released = client.releaseQueryRetirement(authority);
	assert.ok(new Set(["released", "already_released"]).has(released.outcome));
	assert.equal(released.authority.phase, "released");
	assert.ok(
		new Set(["confirmed", "already_absent"]).has(
			client.confirmQueryRetirementRelease(released.authority).outcome,
		),
	);
	return released.authority;
}

test("one shared host lazily binds 1, 5, and 20 isolated fake Queries", async () => {
	for (const count of [1, 5, 20]) {
		const observations = [];
		const ambientConfig = process.env.CLAUDE_CONFIG_DIR;
		const host = createSharedClaudeSdkHost({
			hostGeneration: `host-matrix-${count}`,
			createQuery: fakeQueryFactory(observations),
		});
		assert.equal(host.queryCount, 0);
		assert.equal(observations.length, 0);

		const client = attach(host, `client-matrix-${count}`);
		for (let index = 0; index < count; index += 1) {
			await client.bind(binding(index));
		}

		assert.equal(host.queryCount, count);
		assert.equal(observations.length, count);
		assert.equal(process.env.CLAUDE_CONFIG_DIR, ambientConfig);
		assert.equal(new Set(observations.map(({ env }) => env.CLAUDE_CONFIG_DIR)).size, count);
		assert.equal(new Set(observations.map(({ identity: value }) => value.relayId)).size, count);
		client.detach();
	}
});

test("provider session establishment monotonically advances surviving and replacement bindings", async () => {
	const observations = [];
	const emitters = new Map();
	const createFakeQuery = fakeQueryFactory(observations);
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-provider-session-projection-1",
		createQuery: async (context) => {
			emitters.set(context.binding.identity.runtimeGeneration, context.emit);
			return createFakeQuery(context);
		},
	});
	let client = attach(host, "client-provider-session-projection-1");
	const prepared = binding(501);
	const receipt = await client.bind(prepared);
	const providerSessionId = "session-established-501";
	emitters.get(prepared.identity.runtimeGeneration)("provider_session_initialized", {
		providerSessionId,
	});
	client.detach();

	client = attach(host, "client-provider-session-projection-2");
	const established = { ...prepared, providerSessionId };
	assert.deepEqual(await client.bind(established), receipt);
	assert.equal(client.snapshot().queries[0].providerSessionId, providerSessionId);
	assert.deepEqual(
		await client.bind(prepared),
		receipt,
		"a lost original bind response may replay its weaker pre-initialization request",
	);
	assert.equal(client.snapshot().queries[0].providerSessionId, providerSessionId);
	await assert.rejects(
		client.bind({ ...prepared, providerSessionId: "session-conflict-501" }),
		/dure_claude_sdk_host_runtime_generation_conflict/u,
	);

	const source = { ...binding(502), providerSessionId: "session-source-502" };
	const target = binding(502, 2);
	await client.bind(source);
	const authority = await retireAndAck(client, source, target.identity);
	await client.bind(target, { authority });
	const targetProviderSessionId = "session-target-502";
	emitters.get(target.identity.runtimeGeneration)("provider_session_initialized", {
		providerSessionId: targetProviderSessionId,
	});
	assert.equal(
		client.commitQueryReplacement(authority, target.identity).outcome,
		"target_bound",
	);
	await client.bind({ ...target, providerSessionId: targetProviderSessionId });
	assert.equal(observations.length, 3);
	client.detach();
});

test("a fresh Query seeds its durable replay base exactly once", async () => {
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-replay-base-1",
		createQuery: fakeQueryFactory(),
	});
	const client = attach(host, "client-replay-base-1");
	const prepared = binding(503);
	const receipt = await client.bind(prepared, { replayBase: 7 });
	assert.deepEqual(
		client.replay(prepared.identity, 7).events.map(({ sequence, kind }) => [sequence, kind]),
		[[8, "initialized"]],
	);
	assert.deepEqual(client.replay(prepared.identity, 0).gap, {
		requestedAfter: 0,
		droppedThrough: 7,
	});

	assert.deepEqual(
		await client.bind(prepared, { replayBase: 99 }),
		receipt,
		"an existing Query must never be reseeded by a later bind",
	);
	assert.equal(client.replay(prepared.identity, 7).latestSequence, 8);
	client.detach();
});

test("Query bindings normalize legacy defaults and exact structured selections", async () => {
	const observations = [];
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-structured-selections-1",
		createQuery: fakeQueryFactory(observations),
	});
	const client = attach(host, "client-structured-selections-1");
	await client.bind(binding(300));

	const efforts = ["low", "medium", "high", "xhigh", "max"];
	for (let index = 0; index < efforts.length; index += 1) {
		await client.bind({
			...binding(301 + index),
			effort: efforts[index],
			model: "claude-sonnet-4-6",
			permissionMode: index === 0 ? "skip_permissions" : "default",
		});
	}

	assert.equal(observations[0].permissionMode, "default");
	assert.equal(observations[0].model, null);
	assert.equal(observations[0].effort, null);
	assert.deepEqual(
		observations.slice(1).map(({ effort }) => effort),
		efforts,
	);
	assert.equal(observations[1].permissionMode, "skip_permissions");
	assert.equal(observations[1].model, "claude-sonnet-4-6");
	client.detach();
});

test("Query binding normalization rejects invalid structured selections", async () => {
	const observations = [];
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-invalid-structured-selections-1",
		createQuery: fakeQueryFactory(observations),
	});
	const client = attach(host, "client-invalid-structured-selections-1");
	const invalid = [
		["permissionMode", null, /dure_claude_sdk_host_permission_mode_invalid/u],
		["permissionMode", "bypassPermissions", /dure_claude_sdk_host_permission_mode_invalid/u],
		["model", null, /dure_claude_sdk_host_model_invalid/u],
		["model", "has space", /dure_claude_sdk_host_model_invalid/u],
		["model", "x".repeat(65), /dure_claude_sdk_host_model_invalid/u],
		["effort", null, /dure_claude_sdk_host_effort_invalid/u],
		["effort", "***", /dure_claude_sdk_host_effort_invalid/u],
	];
	for (let index = 0; index < invalid.length; index += 1) {
		const [field, value, expected] = invalid[index];
		await assert.rejects(client.bind({ ...binding(400 + index), [field]: value }), expected);
	}
	assert.equal(observations.length, 0);
	assert.equal(host.queryCount, 0);
	client.detach();
});

test("the maximum retained Query snapshot remains one bounded metadata frame", async () => {
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-snapshot-capacity-1",
		createQuery: fakeQueryFactory(),
	});
	const client = attach(host, "client-snapshot-capacity-1");
	for (let index = 0; index < 128; index += 1) {
		const suffix = String(index).padStart(3, "0");
		const paddedToken = (prefix) => `${prefix}${"x".repeat(124)}${suffix}`;
		await client.bind({
			identity: {
				relayId: paddedToken("r"),
				queryEpoch: paddedToken("q"),
				runtimeGeneration: paddedToken("g"),
			},
			cwd: path.resolve(`/workspace/snapshot/${index}`),
			env: {},
			providerSessionId: paddedToken("s"),
		});
	}
	const frame = encodeHostFrame({
		hostGeneration: host.hostGeneration,
		kind: "response",
		ok: true,
		requestSequence: 1,
		result: client.snapshot(),
		serverSequence: 1,
	});
	assert.ok(frame.length <= MAX_HOST_FRAME_BYTES + 8);
	await assert.rejects(
		client.bind(binding(200)),
		/dure_claude_sdk_host_query_record_capacity_exceeded/u,
	);
	client.detach();
});

test("aggregate snapshots read O(1) interaction counts without cloning Query payloads", async () => {
	let payloadReads = 0;
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-snapshot-interaction-count-1",
		createQuery: async ({ terminal }) => ({
			...passiveInteractionControls(),
			async close() {
				terminal({ code: 0, signal: null });
			},
			async invalidate(reason) {
				terminal({ reason });
			},
			pendingInteractionCount() {
				return 1;
			},
			pendingInteractions() {
				payloadReads += 1;
				return [{ input: { text: "must-not-be-cloned" }, requestId: "pending-1" }];
			},
			async startTurn() {
				return { stopReason: "end_turn" };
			},
		}),
	});
	const client = attach(host, "client-snapshot-interaction-count-1");
	await client.bind(binding(201));
	assert.equal(client.snapshot().queries[0].pendingInteractionCount, 1);
	assert.equal(payloadReads, 0);
	assert.equal(client.pendingInteractions(identity(201)).length, 1);
	assert.equal(payloadReads, 1);
	client.detach();
});

test("client detach preserves Queries and reconnect replays only uncommitted ordered events", async () => {
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-reconnect-1",
		createQuery: fakeQueryFactory(),
	});
	const first = attach(host, "client-reconnect-1");
	const prepared = binding(1);
	await first.bind(prepared);
	await first.startTurn(prepared.identity, {
		clientMessageId: "message-1",
		input: "first",
	});
	const beforeDetach = await waitForReplay(
		first,
		prepared.identity,
		({ latestSequence }) => latestSequence === 4,
	);
	assert.deepEqual(
		beforeDetach.events.map(({ sequence, kind }) => [sequence, kind]),
		[
			[1, "initialized"],
			[2, "user_message_accepted"],
			[3, "assistant_delta"],
			[4, "turn_completed"],
		],
	);
	first.ack(prepared.identity, 2);
	first.detach();

	assert.equal(host.queryCount, 1);
	const second = attach(host, "client-reconnect-2", {
		[prepared.identity.runtimeGeneration]: 2,
	});
	const snapshot = second.snapshot();
	assert.deepEqual(snapshot.queries[0].replay.events, []);
	assert.equal(snapshot.queries[0].replay.hasMore, true);
	const replayed = second.replay(prepared.identity, 2);
	assert.equal(replayed.gap, null);
	assert.deepEqual(
		replayed.events.map(({ sequence, kind }) => [sequence, kind]),
		[
			[3, "assistant_delta"],
			[4, "turn_completed"],
		],
	);
	second.ack(prepared.identity, 4);
	assert.deepEqual(second.replay(prepared.identity, 4).events, []);
	second.detach();
});

test("idle-fenced close preserves a Query that started a turn before replacement", async () => {
	let finishTurn;
	let finishClose;
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-idle-close-1",
		createQuery: async ({ terminal }) => ({
			...passiveInteractionControls(),
			startTurn() {
				return new Promise((resolve) => {
					finishTurn = resolve;
				});
			},
			close() {
				return new Promise((resolve) => {
					finishClose = () => {
						terminal({ code: 0, signal: null });
						resolve();
					};
				});
			},
			async invalidate(reason) {
				terminal({ reason });
			},
		}),
	});
	const client = attach(host, "client-idle-close-1");
	const prepared = binding(202);
	await client.bind(prepared);
	client.startTurn(prepared.identity, {
		clientMessageId: "message-idle-close-1",
		input: "still running",
	});

	await assert.rejects(client.closeQueryIfIdle(prepared.identity), /query_busy/u);
	assert.equal(host.queryCount, 1);
	finishTurn({ stopReason: "end_turn" });
	await waitForReplay(
		client,
		prepared.identity,
		({ latestSequence }) => latestSequence === 3,
	);
	const close = client.closeQueryIfIdle(prepared.identity);
	assert.throws(
		() =>
			client.startTurn(prepared.identity, {
				clientMessageId: "message-idle-close-2",
				input: "must not race retirement",
			}),
		/query_busy/u,
	);
	finishClose();
	await close;
	assert.equal(host.queryCount, 0);
});

test("background work after the turn keeps idle-only effects refused until it ends", async () => {
	let backgroundTasks = 0;
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-background-work-1",
		createQuery: async ({ terminal }) => ({
			...passiveInteractionControls(),
			backgroundTaskCount() {
				return backgroundTasks;
			},
			async startTurn() {
				backgroundTasks = 1;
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
	const client = attach(host, "client-background-work-1");
	const prepared = binding(206);
	await client.bind(prepared);
	client.startTurn(prepared.identity, {
		clientMessageId: "message-background-work-1",
		input: "start a background shell",
	});
	await waitForReplay(
		client,
		prepared.identity,
		({ latestSequence }) => latestSequence === 3,
	);
	assert.equal(client.snapshot().queries[0].state, "waiting_for_input");
	assert.equal(client.snapshot().queries[0].backgroundTaskCount, 1);

	await assert.rejects(
		client.retireQueryIfIdle(prepared.identity),
		/dure_claude_sdk_host_query_background_work/u,
	);
	await assert.rejects(
		client.closeQueryIfIdle(prepared.identity),
		/dure_claude_sdk_host_query_background_work/u,
	);
	assert.equal(host.queryCount, 1, "a refusal leaves the provider process running");
	// The conversation stays open to the person while its work runs.
	client.startTurn(prepared.identity, {
		clientMessageId: "message-background-work-2",
		input: "still here",
	});
	await waitForReplay(
		client,
		prepared.identity,
		({ latestSequence }) => latestSequence === 5,
	);

	backgroundTasks = 0;
	assert.equal(client.snapshot().queries[0].backgroundTaskCount, 0);
	const retired = await client.retireQueryIfIdle(prepared.identity);
	assert.equal(retired.outcome, "retired");
	assert.equal(host.queryCount, 0);
	client.detach();
});

test("force retirement does not wait for background work", async () => {
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-background-force-1",
		createQuery: async ({ terminal }) => ({
			...passiveInteractionControls(),
			backgroundTaskCount() {
				return 3;
			},
			async startTurn() {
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
	const client = attach(host, "client-background-force-1");
	const prepared = binding(207);
	await client.bind(prepared);
	assert.equal((await client.retireQuery(prepared.identity)).outcome, "retired");
	client.detach();
});

test("force retirement fences every provider effect while controller close is pending", async () => {
	let finishClose;
	let answerCalls = 0;
	let interruptCalls = 0;
	let startCalls = 0;
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-force-retire-race-1",
		createQuery: async ({ terminal }) => ({
			...passiveInteractionControls(),
			async answerInteraction() {
				answerCalls += 1;
			},
			close() {
				return new Promise((resolve) => {
					finishClose = () => {
						terminal({ code: 0, signal: null });
						resolve();
					};
				});
			},
			async interruptTurn() {
				interruptCalls += 1;
				return {
					cancelledMessageIds: [],
					receiptAvailable: false,
					stillQueuedMessageIds: [],
				};
			},
			invalidate(reason) {
				terminal({ reason });
			},
			startTurn() {
				startCalls += 1;
				return new Promise(() => {});
			},
		}),
	});
	const client = attach(host, "client-force-retire-race-1");
	const prepared = binding(205);
	await client.bind(prepared);
	client.startTurn(prepared.identity, {
		clientMessageId: "message-force-retire-race-1",
		input: "active effect",
	});
	await Promise.resolve();
	assert.equal(startCalls, 1);

	const retirement = client.retireQuery(prepared.identity);
	assert.throws(
		() =>
			client.startTurn(prepared.identity, {
				clientMessageId: "message-force-retire-race-2",
				input: "must stay fenced",
			}),
		/query_busy/u,
	);
	await assert.rejects(
		client.interruptTurn(prepared.identity, {
			clientMessageId: "message-force-retire-race-1",
			interruptRequestId: "interrupt-force-retire-race-1",
		}),
		/query_busy/u,
	);
	await assert.rejects(
		client.answerInteraction(prepared.identity, {
			clientMessageId: "message-force-retire-race-1",
			decision: "allow",
			kind: "permission",
			requestId: "interaction-force-retire-race-1",
		}),
		/query_busy/u,
	);
	assert.equal(startCalls, 1);
	assert.equal(interruptCalls, 0);
	assert.equal(answerCalls, 0);

	finishClose();
	const retired = await retirement;
	assert.deepEqual(retired.identity, prepared.identity);
	assert.equal(retired.outcome, "retired");
	assert.equal(retired.replayCommitted, false);
	assert.equal(retired.authority.phase, "retired");
});

test("exact retirement retries only after terminal replay has an ACK tombstone", async () => {
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-exact-retirement-1",
		createQuery: fakeQueryFactory(),
	});
	const client = attach(host, "client-exact-retirement-1");
	const prepared = binding(203);
	await client.bind(prepared);
	const retired = await client.retireQueryIfIdle(prepared.identity);
	assert.deepEqual(retired.identity, prepared.identity);
	assert.equal(retired.outcome, "retired");
	assert.equal(retired.replayCommitted, false);
	assert.equal(retired.authority.phase, "retired");
	assert.equal(retired.authority.allowedTarget, null);
	assert.deepEqual(client.queryRetirementStatus(prepared.identity), {
		...retired,
		outcome: "already_retired",
	});
	const replay = client.replay(prepared.identity, 0);
	client.ack(prepared.identity, replay.latestSequence);
	assert.deepEqual(client.queryRetirementStatus(prepared.identity), {
		authority: retired.authority,
		identity: prepared.identity,
		outcome: "already_retired",
		replayCommitted: true,
	});
	assert.deepEqual(await client.retireQueryIfIdle(prepared.identity), {
		authority: retired.authority,
		identity: prepared.identity,
		outcome: "already_retired",
		replayCommitted: true,
	});
	await assert.rejects(
		async () =>
			client.queryRetirementStatus({
				...prepared.identity,
				queryEpoch: "query-conflict-g1",
			}),
		/query_identity_conflict/u,
	);
	await assert.rejects(
		async () => client.queryRetirementStatus(identity(9_999)),
		/stale_query_identity/u,
	);
	const released = client.releaseQueryRetirement(retired.authority);
	assert.deepEqual(released, {
		authority: { ...retired.authority, phase: "released" },
		outcome: "released",
	});
	assert.deepEqual(client.releaseQueryRetirement(retired.authority), released);
	assert.deepEqual(client.confirmQueryRetirementRelease(released.authority), {
		authority: released.authority,
		outcome: "confirmed",
	});
	assert.deepEqual(client.confirmQueryRetirementRelease(released.authority), {
		authority: released.authority,
		outcome: "already_absent",
	});
});

test("durably released terminal retirements do not exhaust tombstone capacity", async () => {
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-retirement-capacity-1",
		createQuery: fakeQueryFactory(),
	});
	const client = attach(host, "client-retirement-capacity-1");
	for (let index = 1_000; index < 1_140; index += 1) {
		const prepared = binding(index);
		await client.bind(prepared);
		const authority = await retireAndAck(client, prepared);
		const released = client.releaseQueryRetirement(authority);
		assert.equal(released.outcome, "released");
		assert.equal(client.confirmQueryRetirementRelease(released.authority).outcome, "confirmed");
	}
	assert.equal(host.queryCount, 0);
});

test("a same-host Claude successor consumes its exact retirement fence", async () => {
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-retirement-successor-1",
		createQuery: fakeQueryFactory(),
	});
	const client = attach(host, "client-retirement-successor-1");
	const source = binding(204);
	await client.bind(source);
	const target = binding(204, 2);
	const authority = await retireAndAck(client, source, target.identity);
	await client.bind(target, { authority });
	const committed = client.commitQueryReplacement(authority, target.identity);
	assert.deepEqual(
		client.commitQueryReplacement(authority, target.identity),
		committed,
	);
	releaseAndConfirm(client, committed.authority);
	assert.equal(host.queryCount, 1);
});

test("a stale retired receipt releases a provider-committed replacement after response loss", async () => {
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-commit-loss-1",
		createQuery: fakeQueryFactory(),
	});
	const client = attach(host, "client-commit-loss-1");
	const source = binding(205);
	const target = binding(205, 2);
	await client.bind(source);
	const retired = await retireAndAck(client, source, target.identity);
	await client.bind(target, { authority: retired });
	client.commitQueryReplacement(retired, target.identity);

	const failedTarget = await retireAndAck(client, target);
	const released = releaseAndConfirm(client, retired);
	assert.deepEqual(released.targetHost, {
		hostGeneration: host.hostGeneration,
		hostInstanceId: host.hostInstanceId,
	});
	releaseAndConfirm(client, failedTarget);
	assert.equal(host.queryCount, 0);
});

test("a dropped replacement bind response replays one exact Query receipt", async () => {
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-bind-replay-1",
		createQuery: fakeQueryFactory(),
	});
	const client = attach(host, "client-bind-replay-1");
	const source = binding(206);
	await client.bind(source);
	const target = binding(206, 2);
	const authority = await retireAndAck(client, source, target.identity);
	const dropped = await client.bind(target, { authority });

	assert.deepEqual(await client.bind(target, { authority }), dropped);
	assert.equal(host.queryCount, 1);
});

test("a fresh host adopts one durably retired source for its exact target", async () => {
	const oldHost = createSharedClaudeSdkHost({
		hostGeneration: "host-retirement-owner-1",
		createQuery: fakeQueryFactory(),
	});
	const oldClient = attach(oldHost, "client-retirement-owner-1");
	const source = binding(207);
	await oldClient.bind(source);
	const target = binding(207, 2);
	const authority = await retireAndAck(oldClient, source, target.identity);

	const freshHost = createSharedClaudeSdkHost({
		hostGeneration: "host-retirement-owner-2",
		createQuery: fakeQueryFactory(),
	});
	const freshClient = attach(freshHost, "client-retirement-owner-2");
	const receipt = await freshClient.bind(target, { authority });
	assert.deepEqual(receipt.identity, target.identity);
	assert.equal(receipt.state, "waiting_for_input");
	assert.deepEqual(receipt.hostIdentity, {
		hostGeneration: freshHost.hostGeneration,
		hostInstanceId: freshHost.hostInstanceId,
	});
	assert.equal(freshHost.queryCount, 1);
});

test("a fresh host reconstructs one v4 retirement authority from durable migration proof", async () => {
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-v4-retirement-recovery-1",
		createQuery: fakeQueryFactory(),
	});
	const client = attach(host, "client-v4-retirement-recovery-1");
	const source = binding(2_070);
	const target = binding(2_070, 2);
	const recovered = client.recoverQueryRetirement(source.identity, {
		allowedTarget: target.identity,
	});

	assert.equal(recovered.outcome, "recovered");
	assert.equal(recovered.replayCommitted, true);
	assert.equal(recovered.authority.phase, "retired");
	assert.deepEqual(recovered.authority.allowedTarget, target.identity);
	await client.bind(target, { authority: recovered.authority });
	const committed = client.commitQueryReplacement(
		recovered.authority,
		target.identity,
	).authority;
	releaseAndConfirm(client, committed);
	assert.equal(host.queryCount, 1);
});

test("v4 retirement recovery rejects an active source and a conflicting successor", async () => {
	const activeHost = createSharedClaudeSdkHost({
		hostGeneration: "host-v4-retirement-active-1",
		createQuery: fakeQueryFactory(),
	});
	const activeClient = attach(activeHost, "client-v4-retirement-active-1");
	const activeSource = binding(2_072);
	await activeClient.bind(activeSource);
	assert.throws(
		() =>
			activeClient.recoverQueryRetirement(activeSource.identity, {
				allowedTarget: binding(2_072, 2).identity,
			}),
		/dure_claude_sdk_host_retirement_authority_conflict/u,
	);

	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-v4-retirement-conflict-1",
		createQuery: fakeQueryFactory(),
	});
	const client = attach(host, "client-v4-retirement-conflict-1");
	const source = binding(2_073);
	client.recoverQueryRetirement(source.identity, {
		allowedTarget: binding(2_073, 2).identity,
	});
	assert.throws(
		() =>
			client.recoverQueryRetirement(source.identity, {
				allowedTarget: binding(2_073, 3).identity,
			}),
		/dure_claude_sdk_host_retirement_authority_conflict/u,
	);

	const unpoisonedHost = createSharedClaudeSdkHost({
		hostGeneration: "host-v4-retirement-invalid-target-1",
		createQuery: fakeQueryFactory(),
	});
	const unpoisonedClient = attach(
		unpoisonedHost,
		"client-v4-retirement-invalid-target-1",
	);
	const unpoisonedSource = binding(2_074);
	for (const invalidTarget of [
		unpoisonedSource.identity,
		{ ...binding(2_075).identity, queryEpoch: unpoisonedSource.identity.queryEpoch },
		{ ...binding(2_076).identity, relayId: unpoisonedSource.identity.relayId },
	]) {
		assert.throws(
			() =>
				unpoisonedClient.recoverQueryRetirement(unpoisonedSource.identity, {
					allowedTarget: invalidTarget,
				}),
			/dure_claude_sdk_host_retirement_authority_invalid/u,
		);
	}
	const validTarget = binding(2_074, 2);
	assert.equal(
		unpoisonedClient.recoverQueryRetirement(unpoisonedSource.identity, {
			allowedTarget: validTarget.identity,
		}).outcome,
		"recovered",
		"an invalid recovery must not poison or consume the source tombstone slot",
	);
});

test("an Attached target replays its own bind receipt without its predecessor", async () => {
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-attached-replay-1",
		createQuery: fakeQueryFactory(),
	});
	const client = attach(host, "client-attached-replay-1");
	const source = binding(208);
	await client.bind(source);
	const target = binding(208, 2);
	const authority = await retireAndAck(client, source, target.identity);
	const attached = await client.bind(target, { authority });

	assert.deepEqual(await client.bind(target), attached);
	assert.equal(host.queryCount, 1);
});

test("an Attached target recreates once after its owning host exits without resending its predecessor", async () => {
	const oldHost = createSharedClaudeSdkHost({
		hostGeneration: "host-attached-restart-1",
		createQuery: fakeQueryFactory(),
	});
	const oldClient = attach(oldHost, "client-attached-restart-1");
	const source = binding(209);
	const target = binding(209, 2);
	await oldClient.bind(source);
	const authority = await retireAndAck(oldClient, source, target.identity);
	await oldClient.bind(target, { authority });
	const committed = oldClient.commitQueryReplacement(authority, target.identity).authority;
	await oldHost.fail("host_process_exited");

	const freshHost = createSharedClaudeSdkHost({
		hostGeneration: "host-attached-restart-1",
		createQuery: fakeQueryFactory(),
	});
	const freshClient = attach(freshHost, "client-attached-restart-2");
	await freshClient.bind(target);
	releaseAndConfirm(freshClient, committed);
	assert.equal(freshHost.queryCount, 1);
});

test("Attached recovery preserves one target across every replacement-finalize response-loss cut", async () => {
	for (const [index, cut] of ["retired", "target_bound", "released"].entries()) {
		const hostGeneration = `host-attached-finalize-${cut}`;
		const oldHost = createSharedClaudeSdkHost({
			hostGeneration,
			createQuery: fakeQueryFactory(),
		});
		const oldClient = attach(oldHost, `client-attached-finalize-${cut}-1`);
		const source = binding(2_080 + index);
		const target = binding(2_080 + index, 2);
		await oldClient.bind(source);
		let authority = await retireAndAck(oldClient, source, target.identity);
		await oldClient.bind(target, { authority });
		if (cut !== "retired") {
			authority = oldClient.commitQueryReplacement(
				authority,
				target.identity,
			).authority;
		}
		if (cut === "released") {
			authority = oldClient.releaseQueryRetirement(authority).authority;
		}
		await oldHost.fail("host_process_exited");

		const freshHost = createSharedClaudeSdkHost({
			hostGeneration,
			createQuery: fakeQueryFactory(),
		});
		const freshClient = attach(freshHost, `client-attached-finalize-${cut}-2`);
		const receipt = await freshClient.bind(target);
		if (cut === "retired") {
			authority = freshClient.commitQueryReplacement(
				authority,
				target.identity,
			).authority;
		}
		if (cut !== "released") {
			authority = freshClient.releaseQueryRetirement(authority).authority;
		}
		assert.ok(
			new Set(["confirmed", "already_absent"]).has(
				freshClient.confirmQueryRetirementRelease(authority).outcome,
			),
		);
		assert.deepEqual(receipt.identity, target.identity);
		assert.equal(freshHost.queryCount, 1);
	}
});

test("more than 129 pre-bind repairs retarget one source authority without leaking tombstones", async () => {
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-pre-bind-repairs-1",
		createQuery: fakeQueryFactory(),
	});
	const client = attach(host, "client-pre-bind-repairs-1");
	const source = binding(2_100);
	let target = binding(2_100, 2);
	await client.bind(source);
	let authority = await retireAndAck(client, source, target.identity);
	for (let generation = 3; generation < 143; generation += 1) {
		target = binding(2_100, generation);
		authority = client.retargetQueryRetirement(authority, target.identity).authority;
	}
	await client.bind(target, { authority });
	const committed = client.commitQueryReplacement(authority, target.identity).authority;
	releaseAndConfirm(client, committed);
	assert.equal(host.queryCount, 1);
});

test("an imported cross-host retirement authority admits its exact replacement bind", async () => {
	const oldHost = createSharedClaudeSdkHost({
		hostGeneration: "host-imported-authority-old",
		createQuery: fakeQueryFactory(),
	});
	const oldClient = attach(oldHost, "client-imported-authority-old");
	const source = binding(2_150);
	await oldClient.bind(source);
	const sourceAuthority = await retireAndAck(oldClient, source);

	const replacementHost = createSharedClaudeSdkHost({
		hostGeneration: "host-imported-authority-new",
		createQuery: fakeQueryFactory(),
	});
	const replacementClient = attach(
		replacementHost,
		"client-imported-authority-new",
	);
	const target = binding(2_150, 2);
	const replacementAuthority = replacementClient.retargetQueryRetirement(
		sourceAuthority,
		target.identity,
	).authority;
	const conflictingAuthority = {
		...replacementAuthority,
		sourceHost: {
			...replacementAuthority.sourceHost,
			hostInstanceId: `${replacementAuthority.sourceHost.hostInstanceId}-conflict`,
		},
	};

	await assert.rejects(
		replacementClient.bind(target, { authority: conflictingAuthority }),
		/dure_claude_sdk_host_replacement_authority_conflict/u,
	);
	const receipt = await replacementClient.bind(target, {
		authority: replacementAuthority,
	});

	assert.deepEqual(receipt.identity, target.identity);
	assert.equal(replacementHost.queryCount, 1);
	oldClient.detach();
	replacementClient.detach();
});

test("more than 129 post-bind failures transfer one exact retirement authority", async () => {
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-post-bind-repairs-1",
		createQuery: fakeQueryFactory(),
	});
	const client = attach(host, "client-post-bind-repairs-1");
	const source = binding(2_200);
	await client.bind(source);
	let target = binding(2_200, 2);
	let sourceAuthority = await retireAndAck(client, source, target.identity);
	for (let generation = 2; generation < 142; generation += 1) {
		await client.bind(target, { authority: sourceAuthority });
		client.commitQueryReplacement(sourceAuthority, target.identity);
		const targetAuthority = await retireAndAck(client, target);
		releaseAndConfirm(client, sourceAuthority);
		if (generation === 141) {
			releaseAndConfirm(client, targetAuthority);
		} else {
			target = binding(2_200, generation + 1);
			sourceAuthority = client.retargetQueryRetirement(
				targetAuthority,
				target.identity,
			).authority;
		}
	}
	assert.equal(host.queryCount, 0);
});

test("pending interactions survive detach while exact answers and interrupts stay Query-fenced", async () => {
	let controller;
	let interruptCalls = 0;
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-interactions-1",
		createQuery: async ({ emit, terminal }) => {
			let activeClientMessageId;
			let activeTurnResolve;
			let pending = [];
			controller = {
				async answerInteraction(answer) {
					const request = pending.find(({ requestId }) => requestId === answer.requestId);
					if (!request) throw agentSdkError("interaction_stale");
					if (
						answer.clientMessageId !== request.clientMessageId ||
						answer.kind !== request.kind
					) {
						throw agentSdkError("interaction_identity_mismatch");
					}
					pending = [];
					emit("interaction_resolved", {
						clientMessageId: answer.clientMessageId,
						kind: answer.kind,
						outcome: answer.decision,
						requestId: answer.requestId,
					});
					activeTurnResolve({ stopReason: "end_turn" });
					return { outcome: answer.decision, requestId: answer.requestId };
				},
				async close() {
					terminal({ code: 0, signal: null });
				},
				async interruptTurn({ clientMessageId }) {
					if (clientMessageId !== activeClientMessageId) {
						throw new Error("dure_claude_agent_sdk_stale_turn_identity");
					}
					interruptCalls += 1;
					activeTurnResolve({ stopReason: "interrupted" });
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
							Object.freeze({
								clientMessageId,
								input: Object.freeze({ path: "/workspace/file.txt" }),
								kind: "permission",
								requestId: "interaction-request-1",
								toolName: "Read",
								toolUseId: "tool-use-1",
							}),
						];
						emit("interaction_requested", pending[0]);
					}
					return new Promise((resolve) => {
						activeTurnResolve = resolve;
					});
				},
			};
			return controller;
		},
	});
	const prepared = binding(11);
	const first = attach(host, "client-interactions-1");
	await first.bind(prepared);
	first.startTurn(prepared.identity, {
		clientMessageId: "message-interactions-1",
		input: "permission",
	});
	const requested = await waitForReplay(first, prepared.identity, ({ events }) =>
		events.some(({ kind }) => kind === "interaction_requested"),
	);
	const requestSequence = requested.events.find(
		({ kind }) => kind === "interaction_requested",
	).sequence;
	first.ack(prepared.identity, requestSequence);
	first.detach();

	const second = attach(host, "client-interactions-2", {
		[prepared.identity.runtimeGeneration]: requestSequence,
	});
	assert.equal(second.snapshot().queries[0].pendingInteractionCount, 1);
	assert.deepEqual(second.pendingInteractions(prepared.identity), [
		{
			clientMessageId: "message-interactions-1",
			input: { path: "/workspace/file.txt" },
			kind: "permission",
			requestId: "interaction-request-1",
			toolName: "Read",
			toolUseId: "tool-use-1",
		},
	]);
	await assert.rejects(
		second.answerInteraction(prepared.identity, {
			clientMessageId: "message-interactions-1",
			decision: "allow",
			kind: "permission",
			requestId: "interaction-request-stale",
		}),
		/dure_claude_sdk_host_interaction_stale/u,
	);
	await second.answerInteraction(prepared.identity, {
		clientMessageId: "message-interactions-1",
		decision: "allow",
		kind: "permission",
		requestId: "interaction-request-1",
	});
	await waitForReplay(second, prepared.identity, ({ events }) =>
		events.some(({ kind }) => kind === "turn_completed"),
	);
	assert.equal(second.snapshot().queries[0].pendingInteractionCount, 0);
	assert.deepEqual(second.pendingInteractions(prepared.identity), []);
	await assert.rejects(
		second.answerInteraction(prepared.identity, {
			clientMessageId: "message-interactions-1",
			decision: "allow",
			kind: "permission",
			requestId: "interaction-request-1",
		}),
		/dure_claude_sdk_host_interaction_stale/u,
	);

	second.startTurn(prepared.identity, {
		clientMessageId: "message-interrupt-1",
		input: "interrupt",
	});
	const interrupt = {
		clientMessageId: "message-interrupt-1",
		interruptRequestId: "interrupt-request-1",
	};
	assert.deepEqual(await second.interruptTurn(prepared.identity, interrupt), {
		cancelledClientMessageIds: [],
		cancelledMessageIds: [],
		clientMessageId: "message-interrupt-1",
		interruptRequestId: "interrupt-request-1",
		receiptAvailable: true,
		stillQueuedMessageIds: [],
	});
	assert.deepEqual(await second.interruptTurn(prepared.identity, interrupt), {
		cancelledClientMessageIds: [],
		cancelledMessageIds: [],
		clientMessageId: "message-interrupt-1",
		interruptRequestId: "interrupt-request-1",
		receiptAvailable: true,
		stillQueuedMessageIds: [],
	});
	assert.equal(interruptCalls, 1);
	await assert.rejects(
		second.interruptTurn(prepared.identity, {
			clientMessageId: "message-interrupt-1",
			interruptRequestId: "interrupt-request-2",
		}),
		/dure_claude_sdk_host_turn_interrupt_conflict/u,
	);
	second.detach();
});

test("replay pages fit the control frame instead of embedding a whole Query ring", async () => {
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-page-1",
		createQuery: async ({ emit, terminal }) => ({
			...passiveInteractionControls(),
			async startTurn() {
				for (let index = 0; index < 140; index += 1) {
					emit("assistant_delta", { index, text: "x".repeat(1_024) });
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
	const client = attach(host, "client-page-1");
	const prepared = binding(9);
	await client.bind(prepared);
	client.startTurn(prepared.identity, {
		clientMessageId: "message-page-1",
		input: "page",
	});
	await waitForReplay(client, prepared.identity, ({ latestSequence }) => latestSequence === 143);

	const firstPage = client.replay(prepared.identity, 0);
	assert.equal(firstPage.hasMore, true);
	assert.ok(firstPage.events.length < firstPage.latestSequence);
	const secondPage = client.replay(prepared.identity, firstPage.nextAfterSequence);
	assert.equal(secondPage.events[0].sequence, firstPage.nextAfterSequence + 1);
	assert.equal(secondPage.latestSequence, firstPage.latestSequence);
	client.detach();
});

test("an ambiguously failed turn keeps one idempotent acceptance receipt", async () => {
	let starts = 0;
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-failed-turn-1",
		createQuery: async ({ terminal }) => ({
			...passiveInteractionControls(),
			async startTurn() {
				starts += 1;
				throw new Error("provider_turn_failed");
			},
			async close() {
				terminal({ code: 0, signal: null });
			},
			async invalidate(reason) {
				terminal({ reason });
			},
		}),
	});
	const client = attach(host, "client-failed-turn-1");
	const prepared = binding(7);
	await client.bind(prepared);
	const accepted = client.startTurn(prepared.identity, {
		clientMessageId: "message-failed-turn-1",
		input: "ambiguous",
	});
	await waitForReplay(client, prepared.identity, ({ events }) =>
		events.some(({ kind }) => kind === "turn_failed"),
	);
	assert.deepEqual(
		client.startTurn(prepared.identity, {
			clientMessageId: "message-failed-turn-1",
			input: "ambiguous",
		}),
		accepted,
	);
	await assert.rejects(
		async () =>
			client.startTurn(prepared.identity, {
				clientMessageId: "message-failed-turn-1",
				input: "different-input",
			}),
		/dure_claude_sdk_host_message_id_conflict/u,
	);
	assert.equal(starts, 1);
	client.detach();
});

test("uncommitted turn receipts are bounded and released by canonical acknowledgement", async () => {
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-turn-receipts-1",
		createQuery: fakeQueryFactory(),
	});
	const client = attach(host, "client-turn-receipts-1");
	const prepared = binding(10);
	await client.bind(prepared);
	for (let index = 0; index < 128; index += 1) {
		client.startTurn(prepared.identity, {
			clientMessageId: `message-receipt-${index}`,
			input: `turn-${index}`,
		});
		await waitForReplay(
			client,
			prepared.identity,
			({ latestSequence }) => latestSequence === 1 + (index + 1) * 3,
		);
	}
	assert.throws(
		() =>
			client.startTurn(prepared.identity, {
				clientMessageId: "message-receipt-overflow",
				input: "overflow",
			}),
		/dure_claude_sdk_host_turn_receipt_capacity_exceeded/u,
	);
	const latestSequence = client.replay(prepared.identity, 0).latestSequence;
	client.ack(prepared.identity, latestSequence);
	assert.doesNotThrow(() =>
		client.startTurn(prepared.identity, {
			clientMessageId: "message-receipt-after-ack",
			input: "released",
		}),
	);
	client.detach();
});

test("steers of a running turn are bounded and released by canonical acknowledgement", async () => {
	const steered = [];
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-steer-receipts-1",
		createQuery: async (options) => ({
			...await fakeQueryFactory()(options),
			startTurn: () => new Promise(() => {}),
			steerTurn: ({ clientMessageId }) => { steered.push(clientMessageId); },
		}),
	});
	const client = attach(host, "client-steer-receipts-1");
	const prepared = binding(11);
	const { identity } = prepared;
	await client.bind(prepared);
	client.startTurn(identity, { clientMessageId: "long-turn", input: "work" });
	const steer = (index) =>
		client.steerTurn(identity, { clientMessageId: `steer-${index}`, input: `message-${index}` });
	// The running turn holds one of the 128 receipts.
	const accepted = Array.from({ length: 127 }, (_, index) => steer(index));
	assert.throws(() => steer(127), /dure_claude_sdk_host_turn_receipt_capacity_exceeded/u);
	// Until its acceptance is acknowledged, a repeat is the same message.
	client.ack(identity, accepted[125].acceptedEventSequence);
	assert.deepEqual(steer(126), accepted[126]);
	assert.equal(steered.length, 127);

	client.ack(identity, accepted[126].acceptedEventSequence);
	for (let index = 127; index < 400; index += 1) {
		client.ack(identity, steer(index).acceptedEventSequence);
	}
	assert.equal(new Set(steered).size, 400);
	// The turn's own receipt outlives the acknowledged steers.
	assert.throws(
		() => client.startTurn(identity, { clientMessageId: "long-turn", input: "other" }),
		/dure_claude_sdk_host_message_id_conflict/u,
	);
	client.detach();
});

test("owner loss retains a running turn and uncommitted replay until its successor releases them", async () => {
	let finishTurn;
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-owner-release",
		createQuery: async (options) => ({
			...await fakeQueryFactory()(options),
			startTurn: () => new Promise((resolve) => { finishTurn = resolve; }),
		}),
	});
	const original = attach(host, "controller-one");
	const prepared = binding(1);
	await original.bind(prepared);
	original.startTurn(prepared.identity, { clientMessageId: "surviving-turn", input: "continue" });
	await waitForReplay(original, prepared.identity, ({ latestSequence }) => latestSequence === 2);
	original.detach();
	let released = false;
	const release = host.releaseOwner().then(() => { released = true; });
	await Promise.resolve();
	assert.equal(released, false);
	finishTurn({ stopReason: "end_turn" });
	const successor = attach(host, "controller-two");
	await waitForReplay(successor, prepared.identity, ({ latestSequence }) => latestSequence === 3);
	assert.equal(host.queryCount, 1);
	await successor.closeQuery(prepared.identity);
	successor.detach();
	await Promise.resolve();
	assert.equal(released, false, "uncommitted terminal replay is still Host-owned");
	const reader = attach(host, "controller-three");
	const replay = reader.replay(prepared.identity, 0);
	assert.deepEqual(replay.events.map(({ kind }) => kind), [
		"initialized", "user_message_accepted", "turn_completed", "query_exited",
	]);
	reader.ack(prepared.identity, replay.latestSequence);
	await Promise.resolve();
	assert.equal(released, false, "an attached controller retains the Host");
	reader.detach();
	await release;
	assert.equal(released, true);
});

test("bounded replay reports an explicit gap instead of silently accepting a stale cursor", async () => {
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-gap-1",
		createQuery: fakeQueryFactory(),
		replayLimits: { maxEvents: 3, maxBytes: 4_096 },
	});
	const client = attach(host, "client-gap-1");
	const prepared = binding(2);
	await client.bind(prepared);
	await client.startTurn(prepared.identity, {
		clientMessageId: "message-gap-1",
		input: "overflow",
	});

	const replay = await waitForReplay(
		client,
		prepared.identity,
		({ latestSequence }) => latestSequence === 4,
	);
	assert.deepEqual(replay.gap, { requestedAfter: 0, droppedThrough: 1 });
	assert.deepEqual(
		replay.events.map(({ sequence }) => sequence),
		[2, 3, 4],
	);
	client.detach();
});

test("rolling drain rejects new binds and retires old Queries one at a time", async () => {
	const oldHost = createSharedClaudeSdkHost({
		hostGeneration: "host-rolling-old",
		createQuery: fakeQueryFactory(),
	});
	const replacement = createSharedClaudeSdkHost({
		hostGeneration: "host-rolling-new",
		createQuery: fakeQueryFactory(),
	});
	const oldClient = attach(oldHost, "client-rolling-old");
	const newClient = attach(replacement, "client-rolling-new");
	for (let index = 0; index < 5; index += 1) await oldClient.bind(binding(index));

	assert.deepEqual(oldClient.beginDrain().map((value) => value.runtimeGeneration), [
		"runtime-0-g1",
		"runtime-1-g1",
		"runtime-2-g1",
		"runtime-3-g1",
		"runtime-4-g1",
	]);
	await assert.rejects(oldClient.bind(binding(99)), /dure_claude_sdk_host_draining/u);

	for (let index = 0; index < 5; index += 1) {
		await oldClient.closeQuery(identity(index));
		oldClient.ack(
			identity(index),
			oldClient.replay(identity(index), 0).latestSequence,
		);
		await newClient.bind(binding(index, 2));
		assert.equal(oldHost.queryCount, 4 - index);
		assert.equal(replacement.queryCount, index + 1);
	}
	assert.equal(oldHost.state, "drained");
	oldClient.detach();
	newClient.detach();
});

test("a fully committed exited Query releases its retained host record", async () => {
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-record-release-1",
		createQuery: fakeQueryFactory(),
	});
	const client = attach(host, "client-record-release-1");
	const prepared = binding(6);
	await client.bind(prepared);
	client.beginDrain();
	await client.closeQuery(prepared.identity);
	const replay = client.replay(prepared.identity, 0);
	assert.equal(replay.latestSequence, 2);
	client.ack(prepared.identity, replay.latestSequence);
	assert.deepEqual(client.snapshot().queries, []);
	client.detach();
});

test("host crash invalidates every binding and replacements require new complete identities", async () => {
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-crash-old",
		createQuery: fakeQueryFactory(),
	});
	const client = attach(host, "client-crash-old");
	for (let index = 0; index < 5; index += 1) await client.bind(binding(index));

	const affected = await host.fail("host_process_exited");
	assert.equal(host.state, "failed");
	assert.equal(host.queryCount, 0);
	assert.deepEqual(
		affected.map((value) => value.runtimeGeneration),
		["runtime-0-g1", "runtime-1-g1", "runtime-2-g1", "runtime-3-g1", "runtime-4-g1"],
	);
	await assert.rejects(
		async () => client.startTurn(identity(0), { clientMessageId: "stale", input: "stale" }),
		/dure_claude_sdk_host_failed/u,
	);

	const replacement = createSharedClaudeSdkHost({
		hostGeneration: "host-crash-new",
		createQuery: fakeQueryFactory(),
		retiredIdentities: affected,
	});
	const replacementClient = attach(replacement, "client-crash-new");
	await assert.rejects(
		replacementClient.bind(binding(0)),
		/dure_claude_sdk_host_stale_runtime_generation/u,
	);
	const sourceAuthority = replacementClient.queryRetirementStatus(identity(0)).authority;
	const replacementBinding = binding(0, 2);
	const replacementAuthority = replacementClient.retargetQueryRetirement(
		sourceAuthority,
		replacementBinding.identity,
	).authority;
	await replacementClient.bind(replacementBinding, { authority: replacementAuthority });
	await assert.rejects(
		replacementClient.bind(binding(9, 3), { authority: replacementAuthority }),
		/dure_claude_sdk_host_replacement_authority_invalid/u,
	);
	assert.equal(replacement.queryCount, 1);
	replacementClient.detach();
});

test("host failure aborts a Query factory that is still binding", async () => {
	let invalidations = 0;
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-binding-crash-1",
		createQuery: ({ signal, terminal }) =>
			new Promise((resolve) => {
				signal.addEventListener(
					"abort",
					() => {
						resolve({
							...passiveInteractionControls(),
							async startTurn() {},
							async close() {},
							async invalidate() {
								invalidations += 1;
								terminal({ reason: "binding_aborted" });
							},
						});
					},
					{ once: true },
				);
			}),
	});
	const client = attach(host, "client-binding-crash-1");
	const prepared = binding(8);
	const bindingAttempt = client.bind(prepared);
	await Promise.resolve();
	assert.deepEqual(await host.fail("host_process_exited"), [prepared.identity]);
	await assert.rejects(bindingAttempt, /dure_claude_sdk_host_query_exited_during_bind/u);
	assert.equal(invalidations, 1);
});

test("history acquisition reserves one Query and host failure removes it before creation", async () => {
	const history = Promise.withResolvers();
	let queryCreations = 0;
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-history-binding-crash-1",
		createQuery: async () => {
			queryCreations += 1;
			return fakeQueryFactory()({});
		},
		readHistory: () => history.promise,
	});
	const client = attach(host, "client-history-binding-crash-1");
	const prepared = binding(18);
	const bindingAttempt = client.bind(prepared);
	await Promise.resolve();
	await assert.rejects(client.bind(prepared), /dure_claude_sdk_host_query_exited/u);
	assert.deepEqual(await host.fail("host_process_exited"), [prepared.identity]);
	history.resolve({ items: [], status: "complete" });
	await assert.rejects(bindingAttempt, /dure_claude_sdk_host_query_exited_during_bind/u);
	assert.equal(queryCreations, 0);
	assert.equal(host.queryCount, 0);
});

test("mid-turn steering pushes into the running turn exactly once", async () => {
	const steered = [];
	let releaseTurn;
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-steer-1",
		createQuery: async ({ terminal }) => ({
			...passiveInteractionControls(),
			async startTurn() {
				await new Promise((resolve) => {
					releaseTurn = resolve;
				});
				return { stopReason: "end_turn" };
			},
			steerTurn({ clientMessageId, input }) {
				steered.push({ clientMessageId, input });
			},
			async close() {
				terminal({ code: 0, signal: null });
			},
			async invalidate(reason) {
				terminal({ reason });
			},
		}),
	});
	const client = attach(host, "client-steer-1");
	const prepared = binding(31);
	await client.bind(prepared);

	assert.throws(
		() =>
			client.steerTurn(prepared.identity, {
				clientMessageId: "steer-early",
				input: "too soon",
			}),
		/dure_claude_sdk_host_turn_not_running/u,
	);

	client.startTurn(prepared.identity, {
		clientMessageId: "turn-steer-1",
		input: "go",
	});
	const accepted = client.steerTurn(prepared.identity, {
		clientMessageId: "steer-1",
		input: "also check the tests",
	});
	assert.deepEqual(
		client.steerTurn(prepared.identity, {
			clientMessageId: "steer-1",
			input: "also check the tests",
		}),
		accepted,
	);
	assert.throws(
		() =>
			client.steerTurn(prepared.identity, {
				clientMessageId: "steer-1",
				input: "different-input",
			}),
		/dure_claude_sdk_host_message_id_conflict/u,
	);
	assert.deepEqual(steered, [
		{ clientMessageId: "steer-1", input: "also check the tests" },
	]);
	const replay = client.replay(prepared.identity, 0);
	assert.ok(
		replay.events.some(
			({ kind, payload }) =>
				kind === "user_message_accepted" &&
				payload.clientMessageId === "steer-1",
		),
	);

	await new Promise((resolve) => setImmediate(resolve));
	releaseTurn();
	await waitForReplay(client, prepared.identity, ({ events }) =>
		events.some(({ kind }) => kind === "turn_completed"),
	);
	assert.throws(
		() =>
			client.steerTurn(prepared.identity, {
				clientMessageId: "steer-late",
				input: "after the turn",
			}),
		/dure_claude_sdk_host_turn_not_running/u,
	);
	client.detach();
});

test("a controller without a mid-turn channel refuses steering as unsupported", async () => {
	let releaseTurn;
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-steer-unsupported-1",
		createQuery: async ({ terminal }) => ({
			...passiveInteractionControls(),
			async startTurn() {
				await new Promise((resolve) => {
					releaseTurn = resolve;
				});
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
	const client = attach(host, "client-steer-unsupported-1");
	const prepared = binding(32);
	await client.bind(prepared);
	client.startTurn(prepared.identity, {
		clientMessageId: "turn-steer-unsupported-1",
		input: "go",
	});
	assert.throws(
		() =>
			client.steerTurn(prepared.identity, {
				clientMessageId: "steer-unsupported-1",
				input: "mid-turn",
			}),
		/dure_claude_sdk_host_steer_unsupported/u,
	);
	await new Promise((resolve) => setImmediate(resolve));
	releaseTurn();
	await waitForReplay(client, prepared.identity, ({ events }) =>
		events.some(({ kind }) => kind === "turn_completed"),
	);
	client.detach();
});

test("a failed turn forwards the driver's classified reason and Claude's bounded cause", async () => {
	const failure = (fields) => Object.assign(new Error("provider_turn_failed"), fields);
	const words =
		"API Error: 400 Claude Code 2.1.234 does not support this model; version 2.1.290 or newer is required.";
	for (const [index, [thrown, expected, reset]] of [
		[failure({ reason: "usage_limit" }), "usage_limit", {}],
		// Claude's own class, status and words travel with the failure.
		[
			failure({
				reason: "provider_error",
				providerCause: {
					error: "unknown",
					message: words,
					requiredRuntimeVersion: "2.1.290",
					status: 400,
				},
			}),
			"provider_error",
			{
				cause: {
					error: "unknown",
					message: words,
					requiredRuntimeVersion: "2.1.290",
					status: 400,
				},
			},
		],
		// A connection that dropped has no HTTP status; a malformed class or
		// oversized text is dropped, not forwarded.
		[
			failure({
				reason: "provider_error",
				providerCause: {
					error: "Server Error",
					message: "x".repeat(4 * 1024 + 1),
					status: null,
				},
			}),
			"provider_error",
			{},
		],
		[
			failure({
				reason: "provider_error",
				providerCause: {
					error: "server_error",
					message: "API Error: Connection dropped",
					requiredRuntimeVersion: "newer",
					status: 0,
				},
			}),
			"provider_error",
			{
				cause: {
					error: "server_error",
					message: "API Error: Connection dropped",
					requiredRuntimeVersion: null,
					status: null,
				},
			},
		],
		// A limit failure keeps the reset its provider reported; nothing else does.
		[
			failure({ reason: "usage_limit", resetsAtMs: 1_800_000_000_000 }),
			"usage_limit",
			{ resetsAtMs: 1_800_000_000_000 },
		],
		[failure({ reason: "rate_limit", resetsAtMs: "soon" }), "rate_limit", {}],
		[failure({ reason: "provider_error", resetsAtMs: 1_800_000_000_000 }), "provider_error", {}],
		[failure({ reason: "provider secret text" }), null, {}],
		[new Error("provider_turn_failed"), null, {}],
	].entries()) {
		const host = createSharedClaudeSdkHost({
			hostGeneration: `host-failed-reason-${index}`,
			createQuery: async ({ terminal }) => ({
				...passiveInteractionControls(),
				async startTurn() {
					throw thrown;
				},
				async close() {
					terminal({ code: 0, signal: null });
				},
				async invalidate(reason) {
					terminal({ reason });
				},
			}),
		});
		const client = attach(host, `client-failed-reason-${index}`);
		const prepared = binding(7);
		await client.bind(prepared);
		client.startTurn(prepared.identity, {
			clientMessageId: "message-failed-reason-1",
			input: "fail",
		});
		const replay = await waitForReplay(client, prepared.identity, ({ events }) =>
			events.some(({ kind }) => kind === "turn_failed"),
		);
		const failed = replay.events.find(({ kind }) => kind === "turn_failed");
		assert.deepEqual(failed.payload, {
			clientMessageId: "message-failed-reason-1",
			reason: expected,
			...reset,
		});
		client.detach();
	}
});

// hebbianai/dure#2836: Claude begins a turn by itself when a background task
// it started reports back or a wakeup it scheduled fires. That turn runs as
// a prompt's turn does: the Query reads running, a steer joins it, an
// interrupt stops it, and its end is recorded under its own ID.
async function ownTurnFixture(index) {
	const calls = { interrupt: [], start: [], steer: [] };
	const prompts = new Map();
	let hostSide;
	let running;
	const host = createSharedClaudeSdkHost({
		hostGeneration: `host-own-turn-${index}`,
		createQuery: async ({ ownTurn, terminal }) => {
			hostSide = ownTurn;
			return {
				...passiveInteractionControls(),
				// Like the driver, a prompt that reaches a turn Claude began by
				// itself goes on in that turn. The turn settles a few ticks
				// after the provider ended it, as a driver's turn may.
				async startTurn({ clientMessageId }) {
					calls.start.push(clientMessageId);
					if (running) return await running.promise;
					const turn = Promise.withResolvers();
					prompts.set(clientMessageId, turn);
					return await turn.promise;
				},
				steerTurn({ clientMessageId }) {
					calls.steer.push(clientMessageId);
				},
				async interruptTurn({ clientMessageId }) {
					calls.interrupt.push(clientMessageId);
					return { cancelledMessageIds: [], receiptAvailable: true, stillQueuedMessageIds: [] };
				},
				async close() {
					terminal({ code: 0, signal: null });
				},
				async invalidate(reason) {
					terminal({ reason });
				},
			};
		},
	});
	const client = attach(host, `client-own-turn-${index}`);
	const prepared = binding(300 + index);
	await client.bind(prepared);
	return {
		calls,
		client,
		prepared,
		prompts,
		// Claude begins a turn by itself; `heard` settles once the host has.
		begin(clientMessageId) {
			running = Promise.withResolvers();
			const end = running;
			const heard = hostSide({ clientMessageId, completion: end.promise });
			end.promise.then(
				() => {
					if (running === end) running = undefined;
				},
				() => {
					if (running === end) running = undefined;
				},
			);
			return { end, heard };
		},
		turnEvents() {
			return client
				.replay(prepared.identity, 0)
				.events.filter(({ payload }) => typeof payload?.clientMessageId === "string")
				.map(({ kind, payload }) => [kind, payload.clientMessageId]);
		},
		state: () => client.snapshot().queries[0].state,
	};
}

test("a turn Claude begins by itself after a prompt's turn runs as a turn of its own", async () => {
	const fixture = await ownTurnFixture(1);
	const { calls, client, prepared } = fixture;
	client.startTurn(prepared.identity, {
		clientMessageId: "own-prompt-1",
		input: "start a background shell",
	});
	// The task reports back the moment the prompt's turn ended, before the
	// host recorded that end.
	fixture.prompts.get("own-prompt-1").resolve({ stopReason: "end_turn" });
	const own = fixture.begin("provider-turn-1");
	await own.heard;
	assert.equal(fixture.state(), "running", "the Query works on what the task returned");
	await assert.rejects(client.closeQueryIfIdle(prepared.identity), /query_busy/u);

	client.steerTurn(prepared.identity, { clientMessageId: "own-steer-1", input: "and this" });
	assert.deepEqual(calls.steer, ["own-steer-1"], "the person's message steers Claude's turn");
	await client.interruptTurn(prepared.identity, {
		clientMessageId: "provider-turn-1",
		interruptRequestId: "own-interrupt-1",
	});
	assert.deepEqual(calls.interrupt, ["provider-turn-1"], "Stop reaches Claude's turn by its ID");

	own.end.resolve({ stopReason: "end_turn" });
	await waitForReplay(
		client,
		prepared.identity,
		({ events }) => events.filter(({ kind }) => kind === "turn_completed").length === 2,
	);
	assert.equal(fixture.state(), "waiting_for_input");
	assert.deepEqual(fixture.turnEvents(), [
		["user_message_accepted", "own-prompt-1"],
		["turn_completed", "own-prompt-1"],
		["turn_started", "provider-turn-1"],
		["user_message_accepted", "own-steer-1"],
		["turn_completed", "provider-turn-1"],
	]);
	assert.deepEqual(calls.start, ["own-prompt-1"]);
	client.detach();
});

test("a turn Claude begins by itself that fails is recorded as a failed turn", async () => {
	const fixture = await ownTurnFixture(2);
	const { client, prepared } = fixture;
	const own = fixture.begin("provider-turn-2");
	await own.heard;
	const resetsAtMs = Date.now() + 3_600_000;
	own.end.reject(
		Object.assign(new Error("dure_claude_agent_sdk_turn_failed"), {
			providerCause: { error: "rate_limit", message: "You've hit your limit", status: 429 },
			reason: "rate_limit",
			resetsAtMs,
		}),
	);
	const replay = await waitForReplay(client, prepared.identity, ({ events }) =>
		events.some(({ kind }) => kind === "turn_failed"),
	);
	assert.deepEqual(replay.events.find(({ kind }) => kind === "turn_failed").payload, {
		cause: { error: "rate_limit", message: "You've hit your limit", requiredRuntimeVersion: null, status: 429 },
		clientMessageId: "provider-turn-2",
		reason: "rate_limit",
		resetsAtMs,
	});
	assert.equal(fixture.state(), "waiting_for_input");
	client.detach();
});

test("a prompt that reaches the host as Claude begins a turn by itself goes on in that turn", async () => {
	const fixture = await ownTurnFixture(3);
	const { calls, client, prepared } = fixture;
	const own = fixture.begin("provider-turn-3");
	await own.heard;
	// The backend had not recorded Claude's turn yet, so it started a turn
	// for the prompt.
	client.startTurn(prepared.identity, { clientMessageId: "joined-prompt-1", input: "hello" });
	assert.deepEqual(calls.start, ["joined-prompt-1"], "the prompt reached Claude");
	assert.equal(fixture.state(), "running");
	await assert.rejects(
		client.interruptTurn(prepared.identity, {
			clientMessageId: "provider-turn-3",
			interruptRequestId: "own-interrupt-3",
		}),
		/stale_turn_identity/u,
		"the running turn is the prompt's now",
	);
	assert.throws(
		() =>
			client.startTurn(prepared.identity, { clientMessageId: "joined-prompt-2", input: "again" }),
		/query_busy/u,
		"only a turn Claude began by itself takes a prompt in",
	);

	own.end.resolve({ stopReason: "end_turn" });
	await waitForReplay(client, prepared.identity, ({ events }) =>
		events.some(({ kind }) => kind === "turn_completed"),
	);
	assert.deepEqual(fixture.turnEvents(), [
		["turn_started", "provider-turn-3"],
		["user_message_accepted", "joined-prompt-1"],
		["turn_completed", "joined-prompt-1"],
	]);
	assert.equal(fixture.state(), "waiting_for_input");
	client.detach();
});

function pickingQueryFactory(taken, takes = () => true, answered = () => undefined) {
	return async ({ terminal }) => ({
		...passiveInteractionControls(),
		async startTurn() {
			return { stopReason: "end_turn" };
		},
		async takeTurnSettings(pick) {
			if (pick.model === "claude-refused-1") throw agentSdkError("query_closed");
			taken.push(pick);
			await answered(pick);
		},
		takesTurnSettings: takes,
		async close() {
			terminal({ code: 0, signal: null });
		},
		async invalidate(reason) {
			terminal({ reason });
		},
	});
}

test("a live Query takes a pick of its model and effort and is bound as its selection says", async () => {
	const taken = [];
	let takes = true;
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-turn-settings-1",
		createQuery: pickingQueryFactory(taken, () => takes),
	});
	const client = attach(host, "client-turn-settings-1");
	const prepared = { ...binding(700), effort: "high", model: "claude-sonnet-4-6" };
	const picked = { effort: "max", model: "claude-opus-4-6" };
	await client.bind(prepared);
	assert.equal(client.snapshot().queries[0].takesTurnSettings, true);

	assert.deepEqual(await client.takeTurnSettings(prepared.identity, picked), picked);
	assert.deepEqual(taken, [picked]);
	// A bind of this Query is compared with its selection now.
	await client.bind({ ...prepared, ...picked });
	await assert.rejects(client.bind(prepared), /runtime_generation_conflict/u);
	// The same pick again is handed to the session's controller too, which
	// knows whether the session has answered for it.
	await client.takeTurnSettings(prepared.identity, picked);
	assert.deepEqual(taken, [picked, picked]);

	// Leaving the model or the effort for the provider's default is no pick
	// that a running session takes.
	await assert.rejects(
		client.takeTurnSettings(prepared.identity, { effort: "max" }),
		/dure_claude_sdk_host_turn_settings_unsupported/u,
	);
	await assert.rejects(
		client.takeTurnSettings(prepared.identity, { model: "claude-opus-4-6" }),
		/turn_settings_unsupported/u,
	);
	await assert.rejects(
		client.takeTurnSettings(prepared.identity, { effort: "max", model: "not a model" }),
		/model_invalid/u,
	);
	await assert.rejects(client.takeTurnSettings(prepared.identity, null), /turn_settings_invalid/u);
	await assert.rejects(
		client.takeTurnSettings(identity(701), picked),
		/stale_query_identity/u,
	);
	assert.equal(taken.length, 2);
	await client.bind({ ...prepared, ...picked });

	// A pick the session does not take is the Query's selection all the
	// same: its controller tells the session again, and a bind is compared
	// with the selection.
	const refused = { effort: "max", model: "claude-refused-1" };
	await assert.rejects(client.takeTurnSettings(prepared.identity, refused), /query_closed/u);
	await client.bind({ ...prepared, ...refused });
	await assert.rejects(client.bind({ ...prepared, ...picked }), /runtime_generation_conflict/u);
	await client.takeTurnSettings(prepared.identity, { effort: "low", model: "claude-opus-4-6" });
	assert.deepEqual(taken.at(-1), { effort: "low", model: "claude-opus-4-6" });

	takes = false;
	assert.equal(client.snapshot().queries[0].takesTurnSettings, false);
	client.detach();
});

test("a Query that started without a model or effort takes one, and one whose controller knows no pick takes none", async () => {
	const taken = [];
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-turn-settings-2",
		createQuery: async (options) =>
			options.binding.cwd === binding(711).cwd
				? fakeQueryFactory()(options)
				: pickingQueryFactory(taken)(options),
	});
	const client = attach(host, "client-turn-settings-2");
	const plain = binding(710);
	await client.bind(plain);
	assert.deepEqual(await client.takeTurnSettings(plain.identity, {}), { effort: null, model: null });
	await client.bind(plain);
	await client.takeTurnSettings(plain.identity, { model: "claude-opus-4-6" });
	assert.deepEqual(taken.at(-1), { effort: null, model: "claude-opus-4-6" });
	await client.bind({ ...plain, model: "claude-opus-4-6" });

	const older = binding(711);
	await client.bind(older);
	const listed = client
		.snapshot()
		.queries.find((query) => query.identity.runtimeGeneration === older.identity.runtimeGeneration);
	assert.equal(listed.takesTurnSettings, false);
	await assert.rejects(
		client.takeTurnSettings(older.identity, { model: "claude-opus-4-6" }),
		/turn_settings_unsupported/u,
	);
	await client.bind(older);
	client.detach();
});

test("two picks of one Query are taken one after the other, and the later one is what it runs", async () => {
	const taken = [];
	let answerFirst;
	const firstAnswered = new Promise((resolve) => {
		answerFirst = resolve;
	});
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-turn-settings-3",
		createQuery: pickingQueryFactory(
			taken,
			() => true,
			(pick) => (pick.model === "claude-opus-4-6" ? firstAnswered : undefined),
		),
	});
	const client = attach(host, "client-turn-settings-3");
	const prepared = binding(720);
	await client.bind(prepared);

	const first = client.takeTurnSettings(prepared.identity, { model: "claude-opus-4-6" });
	const second = client.takeTurnSettings(prepared.identity, { model: "claude-sonnet-4-6" });
	await new Promise((resolve) => setImmediate(resolve));
	// The session has not answered the first: the second is not sent yet.
	assert.deepEqual(taken, [{ effort: null, model: "claude-opus-4-6" }]);
	answerFirst();
	await Promise.all([first, second]);
	assert.deepEqual(
		taken.map(({ model }) => model),
		["claude-opus-4-6", "claude-sonnet-4-6"],
	);
	await client.bind({ ...prepared, model: "claude-sonnet-4-6" });
	client.detach();
});

test("a Query that replaced another takes a pick and stays the exact target of the one it replaced", async () => {
	const emitters = new Map();
	const createPicking = pickingQueryFactory([]);
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-turn-settings-4",
		createQuery: async (context) => {
			emitters.set(context.binding.identity.runtimeGeneration, context.emit);
			return createPicking(context);
		},
	});
	const client = attach(host, "client-turn-settings-4");
	const picked = { effort: "max", model: "claude-opus-4-6" };

	// A bind whose answer was lost is sent again with the selection the
	// Query has now, and the replacement still commits for it.
	const source = binding(730);
	await client.bind(source);
	const target = { ...binding(730, 2), effort: "high", model: "claude-sonnet-4-6" };
	const authority = await retireAndAck(client, source, target.identity);
	const bound = await client.bind(target, { authority });
	await client.takeTurnSettings(target.identity, picked);
	assert.deepEqual(await client.bind({ ...target, ...picked }, { authority }), bound);
	releaseAndConfirm(client, client.commitQueryReplacement(authority, target.identity).authority);

	// Once the replacement is over, Claude reporting its session still finds
	// the Query as its selection says.
	const laterSource = binding(731);
	await client.bind(laterSource);
	const laterTarget = { ...binding(731, 2), model: "claude-sonnet-4-6" };
	const laterAuthority = await retireAndAck(client, laterSource, laterTarget.identity);
	await client.bind(laterTarget, { authority: laterAuthority });
	releaseAndConfirm(
		client,
		client.commitQueryReplacement(laterAuthority, laterTarget.identity).authority,
	);
	await client.takeTurnSettings(laterTarget.identity, { model: "claude-opus-4-6" });
	emitters.get(laterTarget.identity.runtimeGeneration)("provider_session_initialized", {
		providerSessionId: "session-later-731",
	});
	await client.bind({
		...laterTarget,
		model: "claude-opus-4-6",
		providerSessionId: "session-later-731",
	});
	client.detach();
});

test("a pick for a Query that ended is refused and kept as its selection", async () => {
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-turn-settings-5",
		createQuery: pickingQueryFactory([]),
	});
	const client = attach(host, "client-turn-settings-5");
	const prepared = { ...binding(740), model: "claude-sonnet-4-6" };
	await client.bind(prepared);
	await client.closeQuery(prepared.identity);

	const picked = { model: "claude-opus-4-6" };
	await assert.rejects(client.takeTurnSettings(prepared.identity, picked), /query_exited/u);
	// Its next start names the selection, and is told that the Query ended.
	await assert.rejects(client.bind({ ...prepared, ...picked }), /query_exited/u);
	await assert.rejects(client.bind(prepared), /runtime_generation_conflict/u);
	client.detach();
});

test("a Query that takes turn settings advertises them on initialized and new turn starts, never on steers (#2718)", async () => {
	const taken = [];
	let finishTurn;
	let openOwn;
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-turn-settings-6",
		createQuery: async ({ ownTurn, terminal }) => {
			openOwn = ownTurn;
			return {
				...passiveInteractionControls(),
				startTurn() {
					return new Promise((resolve) => {
						finishTurn = () => resolve({ stopReason: "end_turn" });
					});
				},
				steerTurn() {},
				async takeTurnSettings(pick) {
					taken.push(pick);
				},
				takesTurnSettings: () => true,
				async close() {
					terminal({ code: 0, signal: null });
				},
				async invalidate(reason) {
					terminal({ reason });
				},
			};
		},
	});
	const client = attach(host, "client-turn-settings-6");
	const prepared = { ...binding(750), effort: "low", model: "opus" };
	await client.bind(prepared);

	await client.takeTurnSettings(prepared.identity, { effort: "high", model: "sonnet" });
	client.startTurn(prepared.identity, { clientMessageId: "prompt-1", input: "hello" });
	client.steerTurn(prepared.identity, { clientMessageId: "steer-1", input: "also" });
	finishTurn();
	await new Promise((resolve) => setTimeout(resolve, 10));

	await client.takeTurnSettings(prepared.identity, { effort: "ultracode", model: "fable" });
	let finishOwn;
	await openOwn({
		clientMessageId: "provider-turn-750",
		completion: new Promise((resolve) => {
			finishOwn = () => resolve({ stopReason: "end_turn" });
		}),
	});
	finishOwn();
	await new Promise((resolve) => setTimeout(resolve, 10));

	const events = client.replay(prepared.identity, 0).events;
	const byKind = (kind) => events.filter((event) => event.kind === kind);
	assert.deepEqual(byKind("initialized")[0].payload, {
		providerSessionId: null,
		takesTurnSettings: true,
		model: "opus",
		effort: "low",
	});
	const accepted = byKind("user_message_accepted");
	assert.deepEqual(accepted[0].payload, {
		clientMessageId: "prompt-1",
		turnSettings: { model: "sonnet", effort: "high" },
	});
	// A steer into the running turn carries no new turnSettings.
	assert.deepEqual(accepted[1].payload, { clientMessageId: "steer-1" });
	assert.deepEqual(byKind("turn_started")[0].payload, {
		clientMessageId: "provider-turn-750",
		turnSettings: { model: "fable", effort: "ultracode" },
	});

	// Joining an already-running own turn omits `turnSettings`.
	let finishOwn2;
	await openOwn({
		clientMessageId: "provider-turn-750-join",
		completion: new Promise((resolve) => {
			finishOwn2 = () => resolve({ stopReason: "end_turn" });
		}),
	});
	client.startTurn(prepared.identity, { clientMessageId: "join-1", input: "follow up" });
	finishOwn2();
	await new Promise((resolve) => setTimeout(resolve, 10));
	const joinAccepted = client
		.replay(prepared.identity, 0)
		.events.find(
			(event) =>
				event.kind === "user_message_accepted" &&
				event.payload.clientMessageId === "join-1",
		);
	assert.deepEqual(joinAccepted.payload, { clientMessageId: "join-1" });
	client.detach();
});

test("a Query that does not take turn settings omits turnSettings fields on initialized and turn starts (#2718)", async () => {
	let finishTurn;
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-turn-settings-7",
		createQuery: async ({ terminal }) => ({
			...passiveInteractionControls(),
			startTurn() {
				return new Promise((resolve) => {
					finishTurn = () => resolve({ stopReason: "end_turn" });
				});
			},
			takesTurnSettings: () => false,
			async close() {
				terminal({ code: 0, signal: null });
			},
			async invalidate(reason) {
				terminal({ reason });
			},
		}),
	});
	const client = attach(host, "client-turn-settings-7");
	const prepared = { ...binding(751), effort: "low", model: "opus" };
	await client.bind(prepared);
	client.startTurn(prepared.identity, { clientMessageId: "prompt-old", input: "hello" });
	finishTurn();
	await new Promise((resolve) => setTimeout(resolve, 10));
	const events = client.replay(prepared.identity, 0).events;
	assert.deepEqual(
		events.find((event) => event.kind === "initialized").payload,
		{ providerSessionId: null },
	);
	assert.deepEqual(
		events.find((event) => event.kind === "user_message_accepted").payload,
		{ clientMessageId: "prompt-old" },
	);
	client.detach();
});
