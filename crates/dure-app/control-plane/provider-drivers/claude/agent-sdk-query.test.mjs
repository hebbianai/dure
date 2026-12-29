import assert from "node:assert/strict";
import fs from "node:fs";
import { createRequire } from "node:module";
import os from "node:os";
import path from "node:path";
import { EventEmitter } from "node:events";
import { spawn } from "node:child_process";
import { PassThrough, Readable } from "node:stream";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { fixtureEndpoint, installFixture, windows } from "../../tests/fixtures/claude-host-test.mjs";
import { setPrivateMode } from "./program-launch.mjs";
import { createClaudeQueryInteractionBroker } from "./agent-sdk-interactions.mjs";
import {
	createClaudeAgentSdkQueryFactory,
	providerPermissionModeEvidence,
} from "./agent-sdk-query.mjs";
import {
	claudeRuntimeArtifactDescriptor,
	claudeRuntimeTarget,
} from "./claude-runtime-artifact.mjs";
import { loadPinnedClaudeSdkRuntime } from "./sdk-runtime.mjs";
import { createSharedClaudeSdkHost } from "./shared-sdk-host.mjs";

const SESSION_ID = "11111111-2222-4333-8444-555555555555";
const DCH1_EVENT_MAX_BYTES = 64 * 1024;
// The fixture CLI stands in for the pinned runtime: the artifact, every
// factory and every scripted session report the pinned SDK's versions.
const { claudeCodeVersion: CLAUDE_CODE_VERSION, sdkVersion: SDK_VERSION } = (
	await loadPinnedClaudeSdkRuntime()
).metadata;
const runtimeFixtureRoot = fs.mkdtempSync(path.join(os.tmpdir(), "dure-agent-sdk-runtime-"));
setPrivateMode(runtimeFixtureRoot, 0o700);
const runtimeArtifact = await installFixture({
	claudeCodeVersion: CLAUDE_CODE_VERSION,
	runtimeRoot: path.join(runtimeFixtureRoot, "managed"),
	sdkVersion: SDK_VERSION,
	sourceExecutable: path.resolve(
		path.dirname(fileURLToPath(import.meta.url)),
		"../../tests/fixtures/fake-claude-agent-sdk-cli.mjs",
	),
	target: claudeRuntimeTarget(),
});
const runtimeDescriptor = claudeRuntimeArtifactDescriptor(runtimeArtifact);
test.after(() => fs.rmSync(runtimeFixtureRoot, { force: true, recursive: true }));

class AsyncQueue {
	#done = false;
	#error;
	#values = [];
	#waiters = [];

	push(value) {
		if (this.#done) throw new Error("async_queue_push_after_close");
		const waiter = this.#waiters.shift();
		if (waiter) waiter.resolve({ done: false, value });
		else this.#values.push(value);
	}

	close() {
		if (this.#done) return;
		this.#done = true;
		for (const waiter of this.#waiters.splice(0)) waiter.resolve({ done: true });
	}

	fail(error) {
		if (this.#done) return;
		this.#done = true;
		this.#error = error;
		for (const waiter of this.#waiters.splice(0)) waiter.reject(error);
	}

	next() {
		if (this.#values.length > 0) return Promise.resolve({ done: false, value: this.#values.shift() });
		if (this.#error) return Promise.reject(this.#error);
		if (this.#done) return Promise.resolve({ done: true });
		return new Promise((resolve, reject) => this.#waiters.push({ reject, resolve }));
	}

	[Symbol.asyncIterator]() {
		return this;
	}
}

class FakeSpawnedProcess extends EventEmitter {
	constructor() {
		super();
		this.stdin = new PassThrough();
		this.stdout = new PassThrough();
		this.killed = false;
		this.exitCode = null;
		this.signalCode = null;
		this.hostFailures = [];
	}

	recordHostFailure(reason) {
		this.hostFailures.push(reason);
	}

	kill(signal) {
		if (this.exitCode !== null || this.signalCode !== null) return false;
		this.killed = true;
		this.exit(null, signal);
		return true;
	}

	exit(code, signal) {
		if (this.exitCode !== null || this.signalCode !== null) return;
		this.exitCode = code;
		this.signalCode = signal;
		queueMicrotask(() => this.emit("exit", code, signal));
	}
}

function binding(index = 1, providerSessionId = SESSION_ID) {
	return Object.freeze({
		cwd: path.resolve(`/workspace/claude-${index}`),
		env: Object.freeze({
			CLAUDE_CONFIG_DIR: `/credentials/claude-${index}`,
			DURE_CREDENTIAL_SENTINEL: `profile-${index}`,
			HOME: `/home/claude-${index}`,
			PATH: "/usr/bin:/bin",
		}),
		identity: Object.freeze({
			relayId: `relay-${index}`,
			queryEpoch: `query-${index}`,
			runtimeGeneration: `runtime-${index}`,
		}),
		process: Object.freeze({
			args: Object.freeze([]),
			command: path.resolve(`/opt/dure/claude-${index}`),
			relayCapability: `relay-capability-${index}-0123456789`,
			relayEndpoint: fixtureEndpoint("/private/tmp", `dure-relay-${index}.sock`),
		}),
		providerSessionId,
	});
}

function initializationMessage(prepared) {
	return {
		apiKeySource: "none",
		claude_code_version: CLAUDE_CODE_VERSION,
		cwd: prepared.cwd,
		mcp_servers: [],
		model: "claude-sonnet-4-6",
		output_style: "default",
		permissionMode: "default",
		plugins: [],
		session_id: SESSION_ID,
		skills: [],
		slash_commands: [],
		subtype: "init",
		tools: [],
		type: "system",
		uuid: "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee",
	};
}

function successResult(sdkUserMessageId, result = "hello from Claude") {
	return {
		duration_api_ms: 7,
		duration_ms: 11,
		is_error: false,
		modelUsage: {},
		num_turns: 1,
		permission_denials: [],
		result,
		session_id: SESSION_ID,
		stop_reason: "end_turn",
		subtype: "success",
		total_cost_usd: 0.01,
		type: "result",
		usage: {},
		user_message_uuid: sdkUserMessageId,
		uuid: "bbbbbbbb-cccc-4ddd-8eee-ffffffffffff",
	};
}

// A failed turn's result names the prompt it failed, as the pinned CLI's do.
function errorResult(secret, sdkUserMessageId) {
	return {
		duration_api_ms: 5,
		duration_ms: 8,
		errors: [`provider failed with ${secret}`],
		is_error: true,
		modelUsage: {},
		num_turns: 1,
		permission_denials: [],
		session_id: SESSION_ID,
		stop_reason: null,
		subtype: "error_during_execution",
		terminal_reason: "api_error",
		total_cost_usd: 0,
		type: "result",
		usage: {},
		user_message_uuid: sdkUserMessageId,
		uuid: "cccccccc-dddd-4eee-8fff-000000000000",
	};
}

// The turns Claude runs on its own, with no host prompt, as the pinned CLI
// streams them (#803, #1992). A background task it started reports back, and
// that turn's result names the task notification as its origin. A wakeup it
// scheduled (ScheduleWakeup) fires, and that turn first reports its command,
// which the host never sent, as started; its result names no origin.
const WAKEUP_COMMAND_UUID = "77777777-8888-4999-8aaa-bbbbbbbbbbbb";
const OWN_TURNS = Object.freeze([
	Object.freeze({
		name: "a background task's report",
		opening: () => [],
		result: Object.freeze({ origin: { kind: "task-notification", producer: "session-task" } }),
	}),
	Object.freeze({
		name: "a scheduled wakeup",
		opening: () => [
			commandLifecycle(WAKEUP_COMMAND_UUID, "started", { wakeup_source: "loop_wakeup" }),
		],
		result: Object.freeze({}),
	}),
]);

// How a turn of Claude's own opens: whatever its kind reports first, then a
// fresh init that names the directory Claude's shell is in by then.
function pushOwnTurnOpening(output, prepared, { cwd = prepared.cwd, ownTurn = OWN_TURNS[0] } = {}) {
	for (const message of ownTurn.opening()) output.push(message);
	output.push({ ...initializationMessage(prepared), cwd });
}

// The result of a turn of Claude's own. It names no prompt unless Claude
// took up a host prompt at one of the turn's tool boundaries.
function ownTurnResultMessage(ownTurn, text, foldedPrompt) {
	const result = { ...successResult(foldedPrompt, text), duration_ms: 99, ...ownTurn.result };
	if (foldedPrompt === undefined) delete result.user_message_uuid;
	return result;
}

function pushOwnTurn(output, prepared, text, { cwd, ownTurn = OWN_TURNS[0] } = {}) {
	pushOwnTurnOpening(output, prepared, { cwd, ownTurn });
	pushAssistantMessage(output, { delta: text, providerMessageId: "message-provider-turn" });
	output.push(ownTurnResultMessage(ownTurn, text));
}

// What the CLI writes back when a main-thread tool call returns.
function toolResultMessage(toolUseId) {
	return {
		message: {
			content: [{ content: "tool output", tool_use_id: toolUseId, type: "tool_result" }],
			role: "user",
		},
		parent_tool_use_id: null,
		session_id: SESSION_ID,
		tool_use_result: { bytes: 11, content: "tool output" },
		type: "user",
		uuid: "aaaaaaaa-0000-4111-8222-444444444444",
	};
}

function createRelaySpawnerProbe(observations) {
	return (configuration) => {
		observations.relayConfigurations.push(configuration);
		return (options) => {
			observations.spawnOptions.push(options);
			const child = new FakeSpawnedProcess();
			observations.children.push(child);
			return child;
		};
	};
}

function pushAssistantMessage(
	output,
	{
		delta,
		providerMessageId,
		toolInput = { file_path: "README.md" },
		toolUse = false,
		trailingText = null,
	},
) {
	output.push({
		event: {
			message: { id: providerMessageId, model: "claude-sonnet-4-6" },
			type: "message_start",
		},
		parent_tool_use_id: null,
		session_id: SESSION_ID,
		type: "stream_event",
		uuid: "dddddddd-eeee-4fff-8000-111111111111",
	});
	const blocks = [{ text: delta, type: "text" }];
	if (toolUse) {
		blocks.push({
			id: "tool-use-1",
			input: toolInput,
			name: "Read",
			type: "tool_use",
		});
	}
	if (trailingText !== null) {
		blocks.push({ text: trailingText, type: "text" });
	}
	for (let blockIndex = 0; blockIndex < blocks.length; blockIndex += 1) {
		const block = blocks[blockIndex];
		output.push({
			event: {
				content_block:
					block.type === "text" ? { text: "", type: "text" } : { ...block, input: {} },
				index: blockIndex,
				type: "content_block_start",
			},
			parent_tool_use_id: null,
			session_id: SESSION_ID,
			type: "stream_event",
			uuid: "eeeeeeee-ffff-4000-8111-222222222220",
		});
		if (block.type === "text") {
			output.push({
				event: {
					delta: { text: block.text, type: "text_delta" },
					index: blockIndex,
					type: "content_block_delta",
				},
				parent_tool_use_id: null,
				session_id: SESSION_ID,
				type: "stream_event",
				uuid: "eeeeeeee-ffff-4000-8111-222222222222",
			});
		} else {
			output.push({
				event: {
					delta: {
						partial_json: JSON.stringify(block.input),
						type: "input_json_delta",
					},
					index: blockIndex,
					type: "content_block_delta",
				},
				parent_tool_use_id: null,
				session_id: SESSION_ID,
				type: "stream_event",
				uuid: "eeeeeeee-ffff-4000-8111-222222222223",
			});
		}
		output.push({
			event: { index: blockIndex, type: "content_block_stop" },
			parent_tool_use_id: null,
			session_id: SESSION_ID,
			type: "stream_event",
			uuid: "eeeeeeee-ffff-4000-8111-222222222224",
		});
		output.push({
			message: {
				content: [block],
				id: providerMessageId,
				model: "claude-sonnet-4-6",
				role: "assistant",
				stop_reason: null,
				usage: {},
			},
			parent_tool_use_id: null,
			session_id: SESSION_ID,
			type: "assistant",
			uuid: "ffffffff-0000-4111-8222-333333333333",
		});
	}
	output.push({
		event: { type: "message_stop" },
		parent_tool_use_id: null,
		session_id: SESSION_ID,
		type: "stream_event",
		uuid: "eeeeeeee-ffff-4000-8111-222222222226",
	});
}

function scriptedQuery(
	observations,
	{
		assistantMessages = true,
		beforeResult = [],
		delta = "hello from Claude",
		initializationAfterInput = false,
		result,
		resultError,
		resultPatch = null,
		spawnEnvironment = {},
		trailingText = null,
		toolPreamble = null,
		toolInput = { file_path: "README.md" },
		toolResult = {},
		toolResultError = false,
		supportedModels = null,
		supportedCommands = null,
		initialization = null,
		// The status Claude Code exits with when the query is closed: 1 for
		// a real one, which an abort ends.
		closeExit = [0, null],
	} = {},
) {
	return ({ prompt, options }) => {
		observations.queryOptions.push(options);
		const output = new AsyncQueue();
		const child = options.spawnClaudeCodeProcess({
			args: [],
			command: options.pathToClaudeCodeExecutable,
			cwd: options.cwd,
				env: {
					...options.env,
					CLAUDE_AGENT_SDK_VERSION: SDK_VERSION,
					CLAUDE_CODE_ENTRYPOINT: "sdk-ts",
					...spawnEnvironment,
				},
			signal: new AbortController().signal,
		});
		let closed = false;
		const initializationEvent = () => ({
			...initializationMessage(observations.bindings.at(-1)),
			...(initialization ?? {}),
		});
		if (!initializationAfterInput) {
			queueMicrotask(() => output.push(initializationEvent()));
		}
		void (async () => {
			for await (const message of prompt) {
				observations.inputs.push(message);
				if (initializationAfterInput) {
					output.push(initializationEvent());
				}
				if (resultError) {
					output.push(errorResult(resultError, message.uuid));
					continue;
				}
				if (toolPreamble !== null) {
					pushAssistantMessage(output, {
						delta: toolPreamble,
						providerMessageId: "message-preamble",
						toolInput,
						toolUse: true,
					});
					const resultContent = Object.hasOwn(toolResult, "content")
						? toolResult.content
						: toolResultError
							? "read failed"
							: "tool output";
					const toolResultMessage = {
						message: {
							content: [
								{
									...(toolResult.omitContent ? {} : { content: resultContent }),
									...(Object.hasOwn(toolResult, "isError")
										? { is_error: toolResult.isError }
										: toolResultError
											? { is_error: true }
											: {}),
									tool_use_id: "tool-use-1",
									type: "tool_result",
								},
							],
							role: "user",
						},
						parent_tool_use_id: null,
						session_id: SESSION_ID,
						...(Object.hasOwn(toolResult, "shouldQuery")
							? { shouldQuery: toolResult.shouldQuery }
							: {}),
						...(toolResultError
							? {}
							: {
									tool_use_result: Object.hasOwn(toolResult, "override")
										? toolResult.override
										: { bytes: 11, content: "tool output" },
								}),
						type: "user",
						uuid: "aaaaaaaa-0000-4111-8222-333333333333",
					};
					if (toolResult.replayBeforeLive) {
						output.push({
							...toolResultMessage,
							isReplay: true,
							uuid: "aaaaaaaa-0000-4111-8222-333333333332",
						});
					}
					output.push(toolResultMessage);
				}
				if (assistantMessages) {
					pushAssistantMessage(output, {
						delta,
						providerMessageId: "message-1",
						trailingText,
					});
				}
				for (const before of beforeResult) output.push(before);
				output.push({
					...successResult(message.uuid, result ?? trailingText ?? delta),
					...(resultPatch ?? {}),
				});
			}
		})().catch((error) => output.fail(error));
		return {
			[Symbol.asyncIterator]() {
				return output;
			},
			close() {
				if (closed) return;
				closed = true;
				observations.closeCalls += 1;
				child.exit(...closeExit);
				output.close();
			},
			...(supportedModels
				? { supportedModels: async () => supportedModels }
				: {}),
			...(supportedCommands
				? { supportedCommands: async () => supportedCommands }
				: {}),
			async applyFlagSettings(settings) {
				(observations.flagSettings ??= []).push(settings);
			},
			async interrupt() {
				observations.interruptCalls += 1;
				return undefined;
			},
		};
	};
}

function observations(prepared) {
	return {
		bindings: [prepared],
		children: [],
		closeCalls: 0,
		events: [],
		inputs: [],
		interactionAbortControllers: [],
		interactionResults: [],
		interruptCalls: 0,
		// Each turn Claude began by itself, as the host heard of it, with
		// how it ended once it did.
		ownTurns: [],
		queryOptions: [],
		relayConfigurations: [],
		spawnOptions: [],
		terminals: [],
	};
}

async function waitForCondition(predicate) {
	const deadline = Date.now() + 1_000;
	while (Date.now() < deadline) {
		if (predicate()) return;
		await new Promise((resolve) => setTimeout(resolve, 1));
	}
	throw new Error("agent_sdk_query_condition_timeout");
}

// The host's side of a turn Claude begins by itself: it records the turn
// and lets Claude's stream go on.
// The host's side of `ownTurn`: it notes each turn Claude began by itself,
// what had streamed before it heard, and how the turn ended. A test that
// sets `observed.ownTurnHeard` holds Claude's stream until it settles.
function ownTurnRecorder(observed) {
	return ({ clientMessageId, completion }) => {
		const turn = { clientMessageId, eventsBefore: observed.events.length, outcome: undefined };
		observed.ownTurns.push(turn);
		completion.then(
			(result) => {
				turn.outcome = { result };
			},
			(error) => {
				turn.outcome = { error };
			},
		);
		return observed.ownTurnHeard?.promise ?? Promise.resolve();
	};
}

function interactiveQuery(observed) {
	return ({ prompt, options }) => {
		observed.queryOptions.push(options);
		const output = new AsyncQueue();
		const child = options.spawnClaudeCodeProcess({
			args: [],
			command: options.pathToClaudeCodeExecutable,
			cwd: options.cwd,
			env: options.env,
			signal: new AbortController().signal,
		});
		let activeMessage;
		let closed = false;
		let interruptRelease;
		queueMicrotask(() => output.push(initializationMessage(observed.bindings.at(-1))));
		void (async () => {
			for await (const message of prompt) {
				activeMessage = message;
				observed.inputs.push(message);
				const turnInput = message.message.content[0].text;
				if (turnInput === "permission") {
					const interactionAbort = new AbortController();
					observed.interactionAbortControllers.push(interactionAbort);
					observed.interactionResults.push(
						await options.canUseTool(
							"Read",
							{ file_path: "/workspace/secret.txt" },
							{
								blockedPath: "/workspace/secret.txt",
								decisionReason: "outside reviewed roots",
								description: "Claude will read one file",
								displayName: "Read file",
								requestId: "sdk-permission-request-1",
								matchedAskRule: {
									ruleContent: "/workspace/**",
									source: "projectSettings",
									toolName: "Read",
								},
								signal: interactionAbort.signal,
								suggestions: [
									{ destination: "session", mode: "acceptEdits", type: "setMode" },
								],
								title: "Claude wants to read secret.txt",
								toolUseID: "tool-use-read-1",
							},
						),
					);
				} else if (turnInput === "plan") {
					const interactionAbort = new AbortController();
					observed.interactionAbortControllers.push(interactionAbort);
					const planResult = await options.canUseTool(
						"ExitPlanMode",
						{ plan: `# Plan\n\n${"- step\n".repeat(2_000)}` },
						{
							requestId: "sdk-plan-request-1",
							signal: interactionAbort.signal,
							toolUseID: "tool-use-plan-1",
						},
					);
					observed.interactionResults.push(planResult);
					// The CLI leaves plan mode for its pre-plan mode and reports it.
					if (planResult.behavior === "allow") {
						output.push({
							permissionMode: "default",
							session_id: SESSION_ID,
							status: null,
							subtype: "status",
							type: "system",
							uuid: "cccccccc-dddd-4eee-8fff-000000000000",
						});
					}
				} else if (turnInput === "question") {
					const interactionAbort = new AbortController();
					observed.interactionAbortControllers.push(interactionAbort);
					observed.interactionResults.push(
						await options.canUseTool(
							"AskUserQuestion",
							{
								questions: [
									{
										header: "Database",
										multiSelect: false,
										options: [
											{ description: "Use the local database", label: "SQLite" },
											{ description: "Use the server database", label: "Postgres" },
										],
										question: "Which database should we use?",
									},
								],
							},
							{
								requestId: "sdk-question-request-1",
								signal: interactionAbort.signal,
								toolUseID: "tool-use-question-1",
							},
						),
					);
				} else if (turnInput === "interrupt") {
					await new Promise((resolve) => {
						interruptRelease = resolve;
					});
				} else if (turnInput === "provider turn first") {
					// The prompt arrived while Claude ran a turn of its own with no
					// tool boundary left; the CLI queued it and begins a turn for it
					// once that turn's result is out.
					output.push(commandLifecycle(message.uuid, "queued"));
					pushOwnTurn(output, observed.bindings.at(-1), "background task finished");
					output.push(commandLifecycle(message.uuid, "started"));
				} else if (turnInput.startsWith("background ")) {
					// The CLI's level signal: every live background task after a change.
					const count = Number(turnInput.slice("background ".length));
					output.push({
						session_id: SESSION_ID,
						subtype: "background_tasks_changed",
						tasks: Array.from({ length: count }, (_, index) => ({
							description: `Background task ${index}`,
							task_id: `task-${index}`,
							task_type: "local_bash",
						})),
						type: "system",
						uuid: "dddddddd-eeee-4fff-8000-111111111111",
					});
				}
				output.push(successResult(message.uuid));
				activeMessage = undefined;
				if (turnInput === "provider turn after") {
					// The turn left a background task that reports back after it.
					pushOwnTurn(output, observed.bindings.at(-1), "background task finished");
				} else if (turnInput === "provider turn after cd") {
					// The turn also ran `cd crates/app`, and Claude's shell stays there.
					const prepared = observed.bindings.at(-1);
					pushOwnTurn(output, prepared, "background task finished", {
						cwd: `${prepared.cwd}/crates/app`,
					});
				}
			}
		})().catch((error) => output.fail(error));
		return {
			[Symbol.asyncIterator]() {
				return output;
			},
			close() {
				if (closed) return;
				closed = true;
				observed.closeCalls += 1;
				child.exit(0, null);
				output.close();
			},
			async interrupt() {
				assert.ok(activeMessage);
				observed.interruptCalls += 1;
				interruptRelease?.();
				return { still_queued: ["queued-user-message-1"] };
			},
		};
	};
}

function scriptedStartup(query) {
	return async ({ options }) =>
		Object.freeze({
			close() {},
			query: (prompt) => query({ options, prompt }),
		});
}

function delayedInterruptQuery(observed, acknowledgement) {
	const query = interactiveQuery(observed);
	return (options) => {
		const sdkQuery = query(options);
		return {
			...sdkQuery,
			async interrupt() {
				const receipt = await sdkQuery.interrupt();
				await acknowledgement.promise;
				return receipt;
			},
		};
	};
}

test("the shared owner fences actual Query input across result ACK and reconnect until interrupt settlement", async (t) => {
	const prepared = binding();
	const observed = observations(prepared);
	const acknowledgement = Promise.withResolvers();
	const factory = createClaudeAgentSdkQueryFactory({
		claudeCodeVersion: CLAUDE_CODE_VERSION,
		createRelaySpawner: createRelaySpawnerProbe(observed),
		runtimeArtifact,
		sdkVersion: SDK_VERSION,
		startup: scriptedStartup(delayedInterruptQuery(observed, acknowledgement)),
	});
	const host = createSharedClaudeSdkHost({
		hostGeneration: "host-query-interrupt-fence",
		createQuery: factory,
		readHistory: async () => ({ items: [], status: "complete" }),
	});
	const first = host.attach({
		hostGeneration: host.hostGeneration,
		clientGeneration: "first",
	});
	await first.bind(prepared);
	t.after(async () => {
		acknowledgement.resolve();
		await host.closeQuery(prepared.identity);
	});
	first.startTurn(prepared.identity, {
		clientMessageId: "turn-a",
		input: "interrupt",
	});
	await waitForCondition(() => observed.inputs.length === 1);
	const request = {
		clientMessageId: "turn-a",
		interruptRequestId: "interrupt-a",
	};
	const pending = first.interruptTurn(prepared.identity, request);
	await waitForCondition(
		() => first.snapshot().queries[0].state === "waiting_for_input",
	);
	first.ack(
		prepared.identity,
		first.replay(prepared.identity, 0).latestSequence,
	);
	first.detach();
	const second = host.attach({
		hostGeneration: host.hostGeneration,
		clientGeneration: "second",
	});
	assert.throws(
		() =>
			second.startTurn(prepared.identity, {
				clientMessageId: "turn-b",
				input: "B",
			}),
		/query_busy/u,
	);
	assert.throws(
		() =>
			second.steerTurn(prepared.identity, {
				clientMessageId: "steer-b",
				input: "B",
			}),
		/query_busy/u,
	);
	const replay = second.interruptTurn(prepared.identity, request);
	assert.equal(observed.inputs.length, 1);
	assert.equal(observed.interruptCalls, 1);
	acknowledgement.resolve();
	assert.deepEqual(await replay, await pending);
	second.startTurn(prepared.identity, {
		clientMessageId: "turn-b",
		input: "B",
	});
	await waitForCondition(
		() =>
			observed.inputs.length === 2 &&
			second.snapshot().queries[0].state === "waiting_for_input",
	);
	assert.equal(observed.interruptCalls, 1);
	second.detach();
});

test("a late interrupt acknowledgement cannot publish after exact Query close", async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const acknowledgement = Promise.withResolvers();
	const controller = await createController(
		prepared,
		observed,
		delayedInterruptQuery(observed, acknowledgement),
	);
	const turn = controller.startTurn({
		clientMessageId: "turn-a",
		input: "interrupt",
	});
	await waitForCondition(() => observed.inputs.length === 1);
	const pending = controller.interruptTurn({
		clientMessageId: "turn-a",
		interruptRequestId: "interrupt-a",
	});
	assert.equal(
		observed.interruptCalls,
		1,
		"SDK dispatch follows the identity check without a microtask gap",
	);
	await turn;
	await controller.close();
	const refused = assert.rejects(pending, /query_closed/u);
	acknowledgement.resolve();
	await refused;
	assert.equal(
		observed.events.some(
			({ kind }) => kind === "provider_turn_interrupt_acknowledged",
		),
		false,
	);
	assert.equal(observed.closeCalls, 1);
});

async function createController(prepared, observed, query, factoryOptions = {}) {
	const factory = createClaudeAgentSdkQueryFactory({
		claudeCodeVersion: CLAUDE_CODE_VERSION,
		createRelaySpawner: createRelaySpawnerProbe(observed),
		runtimeArtifact,
		...factoryOptions,
		sdkVersion: SDK_VERSION,
		startup: scriptedStartup(query),
	});
	return factory({
		binding: prepared,
		emit: (kind, payload) => observed.events.push({ kind, payload }),
		ownTurn: ownTurnRecorder(observed),
		onCompaction: observed.onCompaction,
		signal: new AbortController().signal,
		terminal: (value) => observed.terminals.push(value),
	});
}

test("managed memory settings reach the SDK without changing credential or permission options", async () => {
	const prepared = { ...binding(), autoMemoryDirectory: "/data/dure/memories/claude/work/project" };
	const observed = observations(prepared);
	const controller = await createController(prepared, observed, scriptedQuery(observed));
	assert.deepEqual(observed.queryOptions[0].settings, { autoMemoryDirectory: prepared.autoMemoryDirectory });
	assert.equal(observed.queryOptions[0].settingsDelivery, "initialize");
	assert.equal(observed.queryOptions[0].env.CLAUDE_CONFIG_DIR, prepared.env.CLAUDE_CONFIG_DIR);
	assert.equal(observed.queryOptions[0].permissionMode, "default");
	assert.deepEqual(observed.queryOptions[0].settingSources, ["user", "project", "local"]);
	await controller.close();
});

test("launch feature settings reach the SDK initialize settings alongside managed memory", async () => {
	const codeMode = { env: { CLAUDE_CODE_EXPERIMENTAL_CODE_MODE: "1" } };
	for (const [label, extra, expectedSettings] of [
		["code mode alone", { launchSettings: codeMode }, codeMode],
		[
			"code mode with autoMemoryDirectory",
			{
				autoMemoryDirectory: "/data/dure/memories/claude/work/project",
				launchSettings: codeMode,
			},
			{
				autoMemoryDirectory: "/data/dure/memories/claude/work/project",
				env: { CLAUDE_CODE_EXPERIMENTAL_CODE_MODE: "1" },
			},
		],
	]) {
		const prepared = { ...binding(), ...extra };
		const observed = observations(prepared);
		const controller = await createController(prepared, observed, scriptedQuery(observed));
		assert.deepEqual(observed.queryOptions[0].settings, expectedSettings, label);
		assert.equal(observed.queryOptions[0].settingsDelivery, "initialize", label);
		assert.equal(
			Object.hasOwn(observed.queryOptions[0].env, "CLAUDE_CODE_EXPERIMENTAL_CODE_MODE"),
			false,
			label,
		);
		await controller.close();
	}
	const bad = { ...binding(), launchSettings: { env: { CLAUDE_CODE_ENTRYPOINT: "cli" } } };
	await assert.rejects(
		createController(bad, observations(bad), scriptedQuery(observations(bad))),
		/dure_claude_agent_sdk_launch_settings_invalid/u,
	);
});

test("conversation instructions append to the preset without changing the human input", async () => {
	for (const providerSessionId of [null, SESSION_ID]) {
		const original = binding(1, providerSessionId);
		const prepared = {
			...original,
			env: { ...original.env, DURE_ORCHESTRATION_HOME: "/backend/current" },
			instructions: "Dure agent ID: agent-a",
		};
		const observed = observations(prepared);
		const controller = await createController(prepared, observed, scriptedQuery(observed));
		assert.equal(observed.spawnOptions[0].env.DURE_ORCHESTRATION_HOME, "/backend/current");
		assert.deepEqual(observed.queryOptions[0].systemPrompt, {
			preset: "claude_code", type: "preset", append: prepared.instructions,
		});
		await controller.startTurn({ clientMessageId: "context-human-message", input: "Work on my goal." });
		assert.deepEqual(observed.inputs[0].message.content, [{ type: "text", text: "Work on my goal." }]);
		await controller.close();
	}
});

test("the attested runtime artifact overrides an untrusted binding command", async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const controller = await createController(prepared, observed, scriptedQuery(observed), {
		runtimeArtifact,
	});

	assert.equal(
		observed.queryOptions[0].pathToClaudeCodeExecutable,
		runtimeDescriptor.executablePath,
	);
	assert.equal(observed.spawnOptions[0].command, runtimeDescriptor.executablePath);
	assert.deepEqual(
		observed.spawnOptions[0].commandIdentity,
		runtimeDescriptor.executableIdentity,
	);
	await controller.close();
});

test("structured launch selections reach the immutable SDK Query options", async () => {
	const prepared = Object.freeze({
		...binding(),
		effort: "high",
		model: "opus",
		permissionMode: "skip_permissions",
	});
	const observed = observations(prepared);
	const controller = await createController(prepared, observed, scriptedQuery(observed));

	assert.equal(observed.queryOptions[0].model, "opus");
	assert.equal(observed.queryOptions[0].effort, "high");
	assert.equal(observed.queryOptions[0].permissionMode, "bypassPermissions");
	assert.equal(observed.queryOptions[0].allowDangerouslySkipPermissions, true);
	assert.equal(Object.hasOwn(observed.queryOptions[0], "canUseTool"), false);

	await controller.close();
});

test("the provider catalog reaches the timeline as durable evidence", async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		scriptedQuery(observed, {
			supportedModels: [
				{
					value: "default",
					resolvedModel: "claude-fable-5",
					displayName: "Default",
					supportsEffort: true,
					supportedEffortLevels: ["low", "high"],
				},
				{
					value: "fable",
					resolvedModel: "claude-fable-5",
					displayName: "Fable",
					supportsEffort: true,
					supportedEffortLevels: ["low", "medium", "high", "xhigh", "max"],
				},
				{ ignored: true },
			],
		}),
	);
	await waitForCondition(() =>
		observed.events.some(({ kind }) => kind === "provider_catalog"),
	);
	const catalog = observed.events.find(({ kind }) => kind === "provider_catalog");
	assert.deepEqual(catalog.payload, {
		models: [
			{
				value: "default",
				resolvedModel: "claude-fable-5",
				displayName: "Default",
				isDefault: true,
				supportsEffort: true,
				supportedEffortLevels: ["low", "high"],
			},
			{
				value: "fable",
				resolvedModel: "claude-fable-5",
				displayName: "Fable",
				supportsEffort: true,
				supportedEffortLevels: ["low", "medium", "high", "xhigh", "max"],
			},
		],
	});
	await controller.close();
});

test("plan maps to the SDK plan mode while keeping the approval channel", async () => {
	const prepared = Object.freeze({ ...binding(), permissionMode: "plan" });
	const observed = observations(prepared);
	const controller = await createController(prepared, observed, scriptedQuery(observed));

	assert.equal(observed.queryOptions[0].permissionMode, "plan");
	assert.equal(typeof observed.queryOptions[0].canUseTool, "function");
	assert.equal(
		Object.hasOwn(observed.queryOptions[0], "allowDangerouslySkipPermissions"),
		false,
	);

	await controller.close();
});

test("a plan larger than one tool input still reaches the approval request", async () => {
	const prepared = Object.freeze({ ...binding(10, null), permissionMode: "plan" });
	const observed = observations(prepared);
	const controller = await createController(prepared, observed, interactiveQuery(observed));

	const turn = controller.startTurn({ clientMessageId: "plan-message-1", input: "plan" });
	await waitForCondition(() =>
		observed.events.some(({ kind }) => kind === "interaction_requested"),
	);
	const request = controller.pendingInteractions()[0];
	assert.equal(request.toolName, "ExitPlanMode");
	assert.equal(request.kind, "permission");
	assert.ok(Buffer.byteLength(request.input.plan, "utf8") > 8 * 1024);
	await controller.answerInteraction({
		clientMessageId: request.clientMessageId,
		decision: "allow",
		kind: request.kind,
		requestId: request.requestId,
	});
	await turn;
	assert.deepEqual(observed.interactionResults[0], { behavior: "allow" });
	await controller.close();
});

test("a permission request says that it is whole, unless a plan is only named", async () => {
	const requests = [];
	const broker = createClaudeQueryInteractionBroker({
		activeTurn: () => ({ clientMessageId: "message-1" }),
		emit: (kind, payload) => {
			if (kind === "interaction_requested") requests.push(payload);
		},
		identity: { queryEpoch: "1", runtimeGeneration: "1" },
	});
	const answers = [
		["Bash", { command: "ls" }],
		["ExitPlanMode", { plan: "# Plan" }],
		["ExitPlanMode", { planFilePath: "/workspace/plan.md" }],
	].map(([toolName, input], index) =>
		broker.canUseTool(toolName, input, {
			requestId: `request-${index}`,
			signal: new AbortController().signal,
			toolUseID: `tool-${index}`,
		}),
	);
	await waitForCondition(() => requests.length === answers.length);
	assert.deepEqual(
		requests.map(({ presentation }) => presentation.whole),
		[true, true, false],
	);
	broker.cancelAll("test_over");
	await Promise.allSettled(answers);
});

test("an approved plan reports the permission mode Claude continues in", async () => {
	const prepared = Object.freeze({ ...binding(10, null), permissionMode: "plan" });
	const observed = observations(prepared);
	const controller = await createController(prepared, observed, interactiveQuery(observed));

	const turn = controller.startTurn({ clientMessageId: "plan-message-1", input: "plan" });
	await waitForCondition(() =>
		observed.events.some(({ kind }) => kind === "interaction_requested"),
	);
	assert.equal(
		observed.events.some(({ kind }) => kind === "provider_permission_mode"),
		false,
	);
	const request = controller.pendingInteractions()[0];
	await controller.answerInteraction({
		clientMessageId: request.clientMessageId,
		decision: "allow",
		kind: request.kind,
		requestId: request.requestId,
	});
	await turn;
	assert.deepEqual(
		observed.events.filter(({ kind }) => kind === "provider_permission_mode").map(({ payload }) => payload),
		[{ permissionMode: "default", providerPermissionMode: "default" }],
	);
	await controller.close();
});

test("the provider's background task level outlives the turn and replaces itself", async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const controller = await createController(prepared, observed, interactiveQuery(observed));
	assert.equal(controller.backgroundTaskCount(), 0);

	await controller.startTurn({ clientMessageId: "background-message-1", input: "background 2" });
	assert.equal(controller.backgroundTaskCount(), 2, "the turn ended; its tasks still run");
	await controller.startTurn({ clientMessageId: "background-message-2", input: "background 0" });
	assert.equal(controller.backgroundTaskCount(), 0, "an empty level clears every task");
	assert.equal(
		observed.events.some(({ payload }) => payload?.subtype === "background_tasks_changed"),
		false,
		"the level is Query state, not a timeline event",
	);
	await controller.close();
});

// hebbianai/dure#2836: a background task that ends after the turn reports
// back, and Claude begins a turn by itself to work on it. That turn runs as
// one the host started, so the agent reads working and the turn's answer is
// the conversation's latest. Its order is the one the pinned CLI streams:
// the turn ends, the task reports, Claude's own turn starts and then ends.
test("a turn Claude runs on its own after a background task is a turn of its own", async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const controller = await createController(prepared, observed, interactiveQuery(observed));

	const first = await controller.startTurn({
		clientMessageId: "provider-turn-message-1",
		input: "provider turn after",
	});
	await waitForCondition(
		() => observed.terminals.length > 0 || observed.ownTurns[0]?.outcome !== undefined,
	);
	assert.deepEqual(observed.terminals, [], "Claude's own turn is not a stream failure");
	assert.equal(observed.closeCalls, 0);
	assert.equal(observed.children[0].killed, false);
	const [own] = observed.ownTurns;
	assert.equal(observed.ownTurns.length, 1);
	assert.match(own.clientMessageId, /^provider-turn-[0-9a-f-]{36}$/u);
	const kinds = observed.events.map(({ kind }) => kind);
	assert.ok(
		kinds.indexOf("provider_turn_result") < own.eventsBefore &&
			kinds.lastIndexOf("provider_session_initialized") >= own.eventsBefore,
		"the host hears of Claude's turn after the turn before it ended and before Claude's turn streams",
	);
	assert.equal(first.durationMs, 11, "the host's turn ends on its own result");
	assert.deepEqual(
		own.outcome,
		{ result: { ...first, durationMs: 99, sdkUserMessageId: null } },
		"Claude's turn ends on its own result",
	);
	assert.ok(
		observed.events.some(
			({ kind, payload }) =>
				kind === "assistant_delta" && payload.text === "background task finished",
		),
		"what Claude said in its own turn reaches the timeline",
	);

	const next = await controller.startTurn({ clientMessageId: "provider-turn-message-2", input: "hello" });
	assert.equal(next.sdkUserMessageId, observed.inputs[1].uuid);
	assert.equal(observed.ownTurns.length, 1, "a prompt's turn is the host's");
	await controller.close();
});

test("Claude's stream waits until the host has heard of a turn Claude began by itself", async () => {
	const prepared = binding();
	const observed = observations(prepared);
	observed.ownTurnHeard = Promise.withResolvers();
	const controller = await createController(prepared, observed, interactiveQuery(observed));

	await controller.startTurn({ clientMessageId: "own-turn-heard-message-1", input: "provider turn after" });
	await waitForCondition(() => observed.ownTurns.length > 0);
	await new Promise((resolve) => setTimeout(resolve, 20));
	const initialized = () =>
		observed.events.filter(({ kind }) => kind === "provider_session_initialized").length;
	assert.equal(initialized(), 1, "Claude's turn streams nothing before the host heard of it");
	observed.ownTurnHeard.resolve();
	await waitForCondition(() => observed.ownTurns[0].outcome !== undefined);
	assert.equal(initialized(), 2);
	assert.equal(observed.ownTurns[0].outcome.result?.durationMs, 99);
	assert.deepEqual(observed.terminals, []);
	await controller.close();
});

// The CLI's level signal: every live background task after a change.
function backgroundLevel(count) {
	return {
		session_id: SESSION_ID,
		subtype: "background_tasks_changed",
		tasks: Array.from({ length: count }, (_, index) => ({
			description: `Background task ${index}`,
			task_id: `task-${index}`,
			task_type: "local_bash",
		})),
		type: "system",
		uuid: "dddddddd-eeee-4fff-8000-222222222222",
	};
}

// A background task ended and reports back: the pinned CLI streams this,
// then the level without it, then begins a turn on the report.
function taskReport() {
	return {
		output_file: "/tmp/task-0.output",
		session_id: SESSION_ID,
		status: "completed",
		subtype: "task_notification",
		summary: "Background task 0 completed",
		task_id: "task-0",
		type: "system",
		uuid: "dddddddd-eeee-4fff-8000-333333333333",
	};
}

test("a task's report at rest counts as work until Claude's turn on it begins", async () => {
	const prepared = binding();
	const observed = observations(prepared);
	let output;
	const controller = await createController(
		prepared,
		observed,
		steeredQuery(observed, (stream, inputs) => {
			output = stream;
			answerPrompt(stream, inputs.at(-1).uuid, "started the build", "message-1");
			stream.push(backgroundLevel(1));
		}),
		{ reportedTaskGraceMs: 50 },
	);
	const reported = () =>
		observed.events.filter(({ payload }) => payload?.subtype === "task_notification").length;
	await controller.startTurn({ clientMessageId: "reported-task-message-1", input: "build" });
	await waitForCondition(() => controller.backgroundTaskCount() === 1);
	output.push(taskReport());
	output.push(backgroundLevel(0));
	await waitForCondition(() => reported() === 1);
	await new Promise((resolve) => setTimeout(resolve, 10));
	assert.equal(controller.backgroundTaskCount(), 1, "the agent reads working until Claude's turn begins");
	pushOwnTurn(output, prepared, "the build passed");
	await waitForCondition(() => observed.ownTurns[0]?.outcome !== undefined);
	assert.equal(controller.backgroundTaskCount(), 0);

	// A report Claude takes up in no turn counts for the grace at most.
	output.push(backgroundLevel(1));
	output.push(taskReport());
	output.push(backgroundLevel(0));
	await waitForCondition(() => reported() === 2);
	assert.equal(controller.backgroundTaskCount(), 1);
	await waitForCondition(() => controller.backgroundTaskCount() === 0);
	assert.equal(observed.ownTurns.length, 1);
	assert.deepEqual(observed.terminals, []);
	await controller.close();
});

test("a task's report during a turn counts as work from that turn's end until Claude's turn on it begins", async () => {
	const prepared = binding();
	const observed = observations(prepared);
	let output;
	let prompt;
	const controller = await createController(
		prepared,
		observed,
		steeredQuery(observed, (stream, inputs) => {
			output = stream;
			prompt = inputs.at(-1).uuid;
			stream.push(commandLifecycle(prompt, "queued"));
			stream.push(commandLifecycle(prompt, "started"));
			stream.push(backgroundLevel(1));
		}),
		{ reportedTaskGraceMs: 50 },
	);
	const reported = () =>
		observed.events.filter(({ payload }) => payload?.subtype === "task_notification").length;
	// The task ends after the turn's last tool call: Claude reports it while
	// it writes the turn's answer.
	const reportDuring = async (clientMessageId) => {
		const turn = controller.startTurn({ clientMessageId, input: "build" });
		await waitForCondition(() => controller.backgroundTaskCount() === 1);
		const before = reported();
		output.push(taskReport());
		output.push(backgroundLevel(0));
		await waitForCondition(() => reported() === before + 1);
		await new Promise((resolve) => setTimeout(resolve, 80));
		pushAssistantMessage(output, { delta: "the build runs", providerMessageId: "message-1" });
		output.push(successResult(prompt, "the build runs"));
		await turn;
	};

	// Claude begins a turn on the report right after that turn.
	await reportDuring("turn-report-message-1");
	assert.equal(controller.backgroundTaskCount(), 1, "the grace runs from the turn's end");
	pushOwnTurn(output, prepared, "the build passed");
	await waitForCondition(() => observed.ownTurns[0]?.outcome !== undefined);
	assert.equal(controller.backgroundTaskCount(), 0);

	// A report Claude took into the turn counts for the grace after it.
	await reportDuring("turn-report-message-2");
	assert.equal(controller.backgroundTaskCount(), 1);
	await waitForCondition(() => controller.backgroundTaskCount() === 0);
	assert.equal(observed.ownTurns.length, 1);
	assert.deepEqual(observed.terminals, []);
	await controller.close();
});

test("Claude's own turn after its shell changed directory leaves the Query open", async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const controller = await createController(prepared, observed, interactiveQuery(observed));
	const initialized = () =>
		observed.events.filter(({ kind }) => kind === "provider_session_initialized");

	await controller.startTurn({ clientMessageId: "moved-shell-message-1", input: "provider turn after cd" });
	await waitForCondition(() => observed.terminals.length > 0 || initialized().length === 2);
	assert.deepEqual(observed.terminals, [], "a `cd` in a tool call is not a stream failure");
	assert.deepEqual(observed.children[0].hostFailures, []);
	assert.equal(observed.closeCalls, 0);
	assert.deepEqual(
		initialized().map(({ payload }) => payload.cwd),
		[prepared.cwd, prepared.cwd],
		"the session keeps the directory it was launched in",
	);

	const next = await controller.startTurn({ clientMessageId: "moved-shell-message-2", input: "hello" });
	assert.equal(next.sdkUserMessageId, observed.inputs[1].uuid);
	await controller.close();
});

test("a host turn queued behind Claude's own turn completes with its own result", async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const controller = await createController(prepared, observed, interactiveQuery(observed));

	const result = await controller.startTurn({
		clientMessageId: "queued-behind-provider-turn-1",
		input: "provider turn first",
	});
	assert.equal(result.durationMs, 11, "the turn ends on its own result, not on Claude's");
	assert.equal(result.sdkUserMessageId, observed.inputs[0].uuid);
	const turnResults = observed.events.filter(({ kind }) => kind === "provider_turn_result");
	assert.deepEqual(
		turnResults.map(({ payload }) => payload.durationMs),
		[11],
	);
	assert.ok(
		observed.events.some(
			({ kind, payload }) =>
				kind === "assistant_delta" &&
				payload.providerMessageId === `result-${observed.inputs[0].uuid}` &&
				payload.text === "hello from Claude",
		),
		"the turn's own answer is not taken for the text of Claude's turn",
	);

	const next = await controller.startTurn({ clientMessageId: "queued-behind-provider-turn-2", input: "hello" });
	assert.equal(next.sdkUserMessageId, observed.inputs[1].uuid);
	assert.deepEqual(observed.terminals, []);
	await controller.close();
});

test("provider permission modes map to Dure's selections or to none", () => {
	assert.deepEqual(providerPermissionModeEvidence("acceptEdits"), {
		permissionMode: "auto_edit",
		providerPermissionMode: "acceptEdits",
	});
	assert.deepEqual(providerPermissionModeEvidence("bypassPermissions"), {
		permissionMode: "skip_permissions",
		providerPermissionMode: "bypassPermissions",
	});
	assert.deepEqual(providerPermissionModeEvidence("plan"), {
		permissionMode: "plan",
		providerPermissionMode: "plan",
	});
	assert.deepEqual(providerPermissionModeEvidence("auto"), {
		permissionMode: null,
		providerPermissionMode: "auto",
	});
	assert.equal(providerPermissionModeEvidence(""), null);
	assert.equal(providerPermissionModeEvidence(7), null);
	assert.equal(providerPermissionModeEvidence("x".repeat(64)), null);
});

test("the provider's slash commands reach the timeline without terminal-only ones", async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		scriptedQuery(observed, {
			initialization: { terminal_slash_commands: ["statusline"] },
			supportedCommands: [
				{ name: "compact", description: "Clear history but keep a summary", argumentHint: "<instructions>" },
				{ name: "/review", description: "Review a pull request", argumentHint: "", aliases: ["pr", "bad alias"] },
				{ name: "statusline", description: "Terminal only", argumentHint: "" },
				{ name: "compact", description: "duplicate", argumentHint: "" },
				{ name: "no spaces allowed", description: "", argumentHint: "" },
			],
		}),
	);
	await waitForCondition(() =>
		observed.events.some(({ kind }) => kind === "provider_commands"),
	);
	assert.deepEqual(
		observed.events.find(({ kind }) => kind === "provider_commands").payload,
		{
			commands: [
				{
					name: "compact",
					description: "Clear history but keep a summary",
					argumentHint: "<instructions>",
				},
				{ name: "review", description: "Review a pull request", aliases: ["pr"] },
			],
		},
	);
	await controller.close();
});

test("ultracode spawns at xhigh and applies the session setting", async () => {
	const prepared = Object.freeze({ ...binding(), effort: "ultracode" });
	const observed = observations(prepared);
	const controller = await createController(prepared, observed, scriptedQuery(observed));

	assert.equal(observed.queryOptions[0].effort, "xhigh");
	await waitForCondition(() =>
		(observed.flagSettings ?? []).some((settings) => settings.ultracode === true),
	);

	await controller.close();
});

test("a pick of the model or effort reaches the running session as settings", async () => {
	const prepared = Object.freeze({ ...binding(), effort: "high", model: "claude-sonnet-4-6" });
	const observed = observations(prepared);
	const controller = await createController(prepared, observed, scriptedQuery(observed));
	assert.equal(controller.takesTurnSettings(), true);

	// What the Query runs already is not sent again.
	await controller.takeTurnSettings({ effort: "high", model: "claude-sonnet-4-6" });
	assert.deepEqual(observed.flagSettings ?? [], []);
	await controller.takeTurnSettings({ effort: "high", model: "claude-opus-4-6" });
	await controller.takeTurnSettings({ effort: "max", model: "claude-opus-4-6" });
	// ultracode is xhigh with the standing mode on, and leaving it turns the
	// mode off again.
	await controller.takeTurnSettings({ effort: "ultracode", model: "claude-opus-4-6" });
	await controller.takeTurnSettings({ effort: "low", model: "claude-opus-4-6" });
	// A key the pick does not name is not cleared.
	await controller.takeTurnSettings({ effort: null, model: null });
	assert.deepEqual(observed.flagSettings, [
		{ model: "claude-opus-4-6" },
		{ effortLevel: "max" },
		{ effortLevel: "xhigh", ultracode: true },
		{ effortLevel: "low", ultracode: false },
	]);

	await controller.close();
	assert.equal(controller.takesTurnSettings(), false);
	await assert.rejects(
		controller.takeTurnSettings({ effort: "max", model: "claude-opus-4-6" }),
		/query_closed/u,
	);
});

test("a session that never answers a pick does not hold it, and is asked again", async () => {
	const prepared = Object.freeze({ ...binding(), model: "claude-sonnet-4-6" });
	const observed = observations(prepared);
	const scripted = scriptedQuery(observed);
	const asked = [];
	const silent = (input) => ({
		...scripted(input),
		applyFlagSettings(settings) {
			asked.push(settings);
			return new Promise(() => {});
		},
	});
	const controller = await createController(prepared, observed, silent, {
		turnSettingsTimeoutMs: 20,
	});
	const pick = { effort: null, model: "claude-opus-4-6" };
	await assert.rejects(controller.takeTurnSettings(pick), /turn_settings_timeout/u);
	await assert.rejects(controller.takeTurnSettings(pick), /turn_settings_timeout/u);
	assert.deepEqual(asked, [{ model: "claude-opus-4-6" }, { model: "claude-opus-4-6" }]);
	// It may have taken either or neither, so the next pick names all it was
	// told, and so does the start of its next turn.
	await assert.rejects(
		controller.takeTurnSettings({ effort: "high", model: null }),
		/turn_settings_timeout/u,
	);
	assert.deepEqual(asked.at(-1), { effortLevel: "high", model: "claude-opus-4-6" });
	const turn = controller.startTurn({ clientMessageId: "owed-turn-1", input: "go on" });
	assert.equal(asked.length, 4);
	assert.deepEqual(asked.at(-1), { effortLevel: "high", model: "claude-opus-4-6" });
	await turn;
	await controller.close();
});

test("a turn Claude begins by itself is sent the pick its session has yet to answer for", async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const interactive = interactiveQuery(observed);
	const asked = [];
	const silent = (input) => ({
		...interactive(input),
		applyFlagSettings(settings) {
			asked.push(settings);
			return new Promise(() => {});
		},
	});
	const controller = await createController(prepared, observed, silent, {
		turnSettingsTimeoutMs: 20,
	});
	await assert.rejects(
		controller.takeTurnSettings({ effort: null, model: "claude-opus-4-6" }),
		/turn_settings_timeout/u,
	);
	await controller.startTurn({
		clientMessageId: "provider-turn-message-1",
		input: "provider turn after",
	});
	await waitForCondition(() => observed.ownTurns.length > 0);
	// Once by the pick, once ahead of the prompt, once ahead of Claude's own
	// turn.
	assert.deepEqual(asked, Array(3).fill({ model: "claude-opus-4-6" }));
	await waitForCondition(() => observed.ownTurns[0].outcome !== undefined);
	await controller.close();
});

test("a pick decides whether the session's next turn is put into ultracode", async () => {
	const prepared = Object.freeze({ ...binding(21, null), effort: "high" });
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		scriptedQuery(observed, { initializationAfterInput: true }),
		{ initializationTimeoutMs: 20 },
	);
	await controller.takeTurnSettings({ effort: "ultracode", model: null });
	await controller.startTurn({ clientMessageId: "into-ultracode-1", input: "go on" });
	await waitForCondition(() => observed.flagSettings.length === 2);
	assert.deepEqual(observed.flagSettings, [
		{ effortLevel: "xhigh", ultracode: true },
		{ ultracode: true },
	]);

	await controller.takeTurnSettings({ effort: "high", model: null });
	await controller.startTurn({ clientMessageId: "left-ultracode-1", input: "go on" });
	await new Promise((resolve) => setTimeout(resolve, 5));
	assert.deepEqual(observed.flagSettings.slice(2), [{ effortLevel: "high", ultracode: false }]);
	await controller.close();
});

test("auto_edit maps to acceptEdits while keeping the approval channel", async () => {
	const prepared = Object.freeze({
		...binding(),
		permissionMode: "auto_edit",
	});
	const observed = observations(prepared);
	const controller = await createController(prepared, observed, scriptedQuery(observed));

	assert.equal(observed.queryOptions[0].permissionMode, "acceptEdits");
	assert.equal(typeof observed.queryOptions[0].canUseTool, "function");
	assert.equal(
		Object.hasOwn(observed.queryOptions[0], "allowDangerouslySkipPermissions"),
		false,
	);

	await controller.close();
});

test("one persistent SDK Query receives turns through immutable relay-backed options", async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const controller = await createController(prepared, observed, scriptedQuery(observed));
	assert.equal(observed.queryOptions.length, 1);
	const options = observed.queryOptions[0];
	assert.equal(typeof options.canUseTool, "function");
	assert.equal(options.permissionMode, "default");
	assert.equal(Object.hasOwn(options, "allowDangerouslySkipPermissions"), false);
	assert.equal(Object.hasOwn(options, "model"), false);
	assert.equal(Object.hasOwn(options, "effort"), false);
	assert.equal(Object.hasOwn(options, "onUserDialog"), false);
	assert.equal(Object.hasOwn(options, "supportedDialogKinds"), false);
	assert.deepEqual(
		{
			cwd: options.cwd,
			env: options.env,
			forwardSubagentText: options.forwardSubagentText,
			includeHookEvents: options.includeHookEvents,
			includePartialMessages: options.includePartialMessages,
			pathToClaudeCodeExecutable: options.pathToClaudeCodeExecutable,
			persistSession: options.persistSession,
			resume: options.resume,
			settingSources: options.settingSources,
			systemPrompt: options.systemPrompt,
		},
		{
			cwd: prepared.cwd,
			env: {
				...prepared.env,
				CLAUDE_AGENT_SDK_VERSION: SDK_VERSION,
				CLAUDE_CODE_ENTRYPOINT: "sdk-ts",
				DISABLE_AUTOUPDATER: "1",
			},
			forwardSubagentText: false,
			includeHookEvents: false,
			includePartialMessages: true,
			pathToClaudeCodeExecutable: runtimeDescriptor.executablePath,
			persistSession: true,
			resume: SESSION_ID,
			settingSources: ["user", "project", "local"],
			systemPrompt: { preset: "claude_code", type: "preset" },
		},
	);
	assert.deepEqual(observed.relayConfigurations, [
		{
			endpoint: prepared.process.relayEndpoint,
			identity: prepared.identity,
			launchCapability: prepared.process.relayCapability,
		},
	]);

	const result = await controller.startTurn({
		clientMessageId: "12345678-1234-4234-8234-123456789abc",
		input: "say hello",
	});
	assert.match(observed.inputs[0].uuid, /^[0-9a-f]{8}-[0-9a-f]{4}-8[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/u);
	assert.deepEqual(observed.inputs[0].message, {
		content: [{ text: "say hello", type: "text" }],
		role: "user",
	});
	assert.deepEqual(result, {
		durationApiMs: 7,
		durationMs: 11,
		isError: false,
		numTurns: 1,
		providerSessionId: SESSION_ID,
		sdkUserMessageId: observed.inputs[0].uuid,
		stopReason: "end_turn",
		subtype: "success",
		totalCostUsd: 0.01,
	});
	assert.deepEqual(
		observed.events.map(({ kind }) => kind),
		[
			"provider_session_initialized",
			"provider_user_message",
			"assistant_delta",
			"assistant_message_completed",
			"provider_turn_result",
		],
	);
	assert.equal(
		observed.events.find(({ kind }) => kind === "assistant_delta").payload.text,
		"hello from Claude",
	);
	assert.deepEqual(
		observed.ownTurns,
		[],
		"an init before the first prompt begins no turn of Claude's own",
	);

	await controller.close();
	assert.deepEqual(observed.terminals, [{ reason: "closed" }]);
	assert.equal(observed.closeCalls, 1);
});

test("SDK prewarm admits a Query whose public init event follows its first input", async () => {
	const prepared = binding(11, null);
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		scriptedQuery(observed, { initializationAfterInput: true }),
		{ initializationTimeoutMs: 20 },
	);
	await controller.startTurn({
		clientMessageId: "prewarmed-first-turn-1",
		input: "hello after prewarm",
	});
	assert.deepEqual(
		observed.events.map(({ kind }) => kind),
		[
			"provider_user_message",
			"provider_session_initialized",
			"assistant_delta",
			"assistant_message_completed",
			"provider_turn_result",
		],
	);
	await controller.close();
});

test("a successful result supplies assistant text when partial messages are absent", async () => {
	const prepared = binding(12, null);
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		scriptedQuery(observed, { assistantMessages: false }),
	);
	await controller.startTurn({ clientMessageId: "result-only-turn-1", input: "hello" });
	assert.deepEqual(
		observed.events.map(({ kind }) => kind),
		[
			"provider_session_initialized",
			"provider_user_message",
			"assistant_delta",
			"assistant_message_completed",
			"provider_turn_result",
		],
	);
	assert.equal(
		observed.events.find(({ kind }) => kind === "assistant_delta").payload.text,
		"hello from Claude",
	);
	await controller.close();
});

/** What Claude streams for a compaction, as Claude Code 2.1.346 does: the
 * boundary with its trigger, then the summary as a synthetic user message,
 * and after a typed /compact the replayed output of that command. */
function compactionMessages(trigger, summary, { typed = false } = {}) {
	return [
		{
			compact_metadata: { pre_tokens: 15, trigger },
			logical_parent_uuid: "aaaaaaaa-0000-4111-8222-000000000001",
			session_id: SESSION_ID,
			subtype: "compact_boundary",
			type: "system",
			uuid: "aaaaaaaa-0000-4111-8222-000000000002",
		},
		{
			isSynthetic: true,
			message: { content: summary, role: "user" },
			parent_tool_use_id: null,
			session_id: SESSION_ID,
			type: "user",
			uuid: "aaaaaaaa-0000-4111-8222-000000000003",
		},
		...(typed
			? [
					{
						isReplay: true,
						local_command_run: true,
						message: { content: "<local-command-stdout>Compacted</local-command-stdout>", role: "user" },
						parent_tool_use_id: null,
						session_id: SESSION_ID,
						type: "user",
						uuid: "aaaaaaaa-0000-4111-8222-000000000004",
					},
				]
			: []),
	];
}

const RECORDED_SUMMARY =
	"This session is being continued.\n\n<system-reminder>\n<tools-used-before-summary>Bash</tools-used-before-summary>\n</system-reminder>\nSummary:\n1. Fix the menu";

test("a live status times just one compaction without adding a timeline event", async () => {
	const prepared = binding();
	const observed = observations(prepared);
	let output;
	const changes = [];
	observed.onCompaction = (since) => changes.push(since);
	const status = (status) => ({ type: "system", subtype: "status", status, session_id: SESSION_ID, uuid: crypto.randomUUID() });
	const controller = await createController(prepared, observed, steeredQuery(observed, (stream) => {
		output = stream;
		stream.push(status("compacting"));
	}));
	assert.equal(controller.compactingSinceMs(), undefined);
	const turn = controller.startTurn({ clientMessageId: "compact-turn", input: "build" });
	await waitForCondition(() => controller.compactingSinceMs() > 0);
	output.push(status("compacting"));
	output.push(status("requesting"));
	await waitForCondition(() => controller.compactingSinceMs() === undefined);
	output.push(status("compacting"));
	await waitForCondition(() => controller.compactingSinceMs() > 0);
	output.push({ ...status(null), compact_result: "failed" });
	await waitForCondition(() => controller.compactingSinceMs() === undefined);
	output.push(status("compacting"));
	await waitForCondition(() => controller.compactingSinceMs() > 0);
	output.push(compactionMessages("auto", RECORDED_SUMMARY)[0]);
	await waitForCondition(() => controller.compactingSinceMs() === undefined);
	answerPrompt(output, observed.inputs.at(-1).uuid, "done", "message-1");
	await turn;
	assert.deepEqual(changes.map((since) => since === null ? null : since > 0), [true, null, true, null, true, null]);
	assert.equal(observed.events.some(({ payload }) => payload?.status === "compacting"), false);
	await controller.close();
});

test("context usage pairs only the final main request with its own model window", async () => {
	const prepared = binding(42, null);
	const observed = observations(prepared);
	const beforeResult = [];
	const resultPatch = {
		modelUsage: { opus: { contextWindow: 200_000 }, small: { contextWindow: 80_000 } },
		usage: { input_tokens: 987_000, output_tokens: 42 },
	};
	const controller = await createController(prepared, observed,
		scriptedQuery(observed, { assistantMessages: false, beforeResult, resultPatch, initialization: { model: "opus" } }));
	const request = (input, model = "opus", parent = null) => ({
		type: "assistant", session_id: SESSION_ID, parent_tool_use_id: parent,
		message: {
			id: `message-${input}`, model, content: [],
			usage: {
				input_tokens: input, output_tokens: 500,
				cache_read_input_tokens: 100_000, cache_creation_input_tokens: 20_000,
			},
		},
	});
	const compact = compactionMessages("auto", RECORDED_SUMMARY);
	const turns = [
		[request(1), request(3500), request(2, "small", "child")],
		[request(3, "other")],
		[request(4), ...compact],
		[request(5), ...compact, request(500)],
		[request(6), request(-1)],
		[request(7)],
		[],
	];
	for (const [index, messages] of turns.entries()) {
		beforeResult.splice(0, beforeResult.length, ...messages);
		resultPatch.is_error = index >= turns.length - 2;
		const turn = controller.startTurn({ clientMessageId: `usage-${index}`, input: "go" });
		if (resultPatch.is_error) await assert.rejects(turn, { reason: "provider_error" });
		else await turn;
	}
	await controller.close();
	assert.deepEqual(
		observed.events.filter(({ kind }) => kind === "context_usage").map(({ payload }) => payload),
		[
			{ usedTokens: 124_000, capacityTokens: 200_000, model: "opus" },
			{ usedTokens: 121_000, capacityTokens: 200_000, model: "opus" },
			{ usedTokens: 120_507, capacityTokens: 200_000, model: "opus" },
		],
	);
});

const apiModel = "claude-opus-5-5";
const extendedModel = apiModel + "[1m]";
const modelWindows = {
	[extendedModel]: { contextWindow: 1_000_000 },
	[apiModel]: { contextWindow: 200_000 },
};
function mainRequest(model = apiModel) {
	return {
		type: "assistant", session_id: SESSION_ID, parent_tool_use_id: null,
		message: { id: "answer", model, content: [],
			usage: { input_tokens: 100, cache_read_input_tokens: 800, output_tokens: 1 } },
	};
}

test("context usage takes the initialized window, even with a plain subagent, and follows a model change", async () => {
	const prepared = binding(45, null);
	const observed = observations(prepared);
	const beforeResult = [mainRequest(), { ...mainRequest(), parent_tool_use_id: "child" }];
	const resultPatch = { modelUsage: modelWindows };
	const controller = await createController(prepared, observed, scriptedQuery(observed, {
		assistantMessages: false, initialization: { model: extendedModel }, beforeResult, resultPatch,
	}));
	await controller.startTurn({ clientMessageId: "extended", input: "go" });
	resultPatch.modelUsage = { [apiModel]: modelWindows[apiModel] };
	await controller.startTurn({ clientMessageId: "wrong-window", input: "go" });
	await controller.takeTurnSettings({ model: "claude-haiku-5", effort: null });
	resultPatch.modelUsage = { ...modelWindows, "claude-haiku-5": { contextWindow: 100_000 } };
	await controller.startTurn({ clientMessageId: "wrong-message", input: "go" });
	beforeResult.splice(0, beforeResult.length, mainRequest("claude-haiku-5"));
	await controller.startTurn({ clientMessageId: "changed", input: "go" });
	await controller.close();
	assert.deepEqual(
		observed.events.filter(({ kind }) => kind === "context_usage").map(({ payload }) => payload),
		[
			{ model: extendedModel, usedTokens: 901, capacityTokens: 1_000_000 },
			{ model: "claude-haiku-5", usedTokens: 901, capacityTokens: 100_000 },
		],
	);
});

test("context usage keeps the real main request before an API error or synthetic message", async () => {
	const prepared = binding(47, null);
	const observed = observations(prepared);
	const error = apiErrorMessage("server_error", "API Error: 529 Overloaded");
	const beforeResult = [];
	const controller = await createController(prepared, observed, scriptedQuery(observed, {
		assistantMessages: false, initialization: { model: extendedModel }, beforeResult,
		resultPatch: { modelUsage: modelWindows, is_error: true, result: "API Error: 529 Overloaded" },
	}));
	for (const [index, failure] of [
		error,
		{ ...error, error: undefined },
		{ ...mainRequest(), error: "server_error", message: { ...mainRequest().message, usage: {} } },
	].entries()) {
		beforeResult.splice(0, beforeResult.length, mainRequest(), failure);
		await assert.rejects(controller.startTurn({ clientMessageId: `failed-${index}`, input: "go" }));
	}
	await controller.close();
	assert.deepEqual(
		observed.events.filter(({ kind }) => kind === "context_usage").map(({ payload }) => payload),
		Array(3).fill({ model: extendedModel, usedTokens: 901, capacityTokens: 1_000_000 }),
	);
});

// steeredQuery starts as claude-sonnet-4-6. A pick takes effect on a later
// call, so even a message arriving after it may be from the previous model.
const initialModel = "claude-sonnet-4-6";
for (const [pick, ran, expected] of [
	["default", initialModel, initialModel],
	["opus", apiModel, extendedModel],
	["opus", initialModel, initialModel],
	["unknown", initialModel, initialModel],
]) {
	test(`context usage after picking ${pick} mid-turn records the model that ran ${ran}`, async () => {
		const prepared = binding(48, null);
		const observed = observations(prepared);
		const modelUsage = { ...modelWindows, [initialModel]: { contextWindow: 100_000 } };
		let stream;
		const query = steeredQuery(observed, (output) => {
			stream = output;
			output.push(mainRequest(initialModel));
		});
		const controller = await createController(prepared, observed, (options) => ({
			...query(options),
			async supportedModels() {
				return [
					{ value: "opus", resolvedModel: extendedModel },
					{ value: "default", resolvedModel: initialModel },
				];
			},
			async applyFlagSettings() {},
		}));
		const turn = controller.startTurn({ clientMessageId: "alias", input: "go" });
		await waitForCondition(() => ["provider_catalog", "assistant_message_completed"].every(
			(name) => observed.events.some(({ kind }) => kind === name),
		));
		await controller.takeTurnSettings({ model: pick, effort: null });
		const next = mainRequest(ran);
		next.message.id = "next";
		next.message.usage.output_tokens = 100;
		stream.push(next);
		stream.push({ ...successResult(observed.inputs[0].uuid), modelUsage });
		await turn;
		await controller.close();
		assert.deepEqual(
			observed.events.filter(({ kind }) => kind === "context_usage").map(({ payload }) => payload),
			[{ model: expected, usedTokens: 1000, capacityTokens: modelUsage[expected].contextWindow }],
		);
	});
}

test("context usage keeps the turn's request when a queued steer gets only an API error", async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const modelUsage = { [initialModel]: { contextWindow: 200_000 } };
	const controller = await createController(prepared, observed, steeredQuery(observed, (output, inputs) => {
		if (inputs.length < 2) return;
		const [prompt, steer] = inputs.map(({ uuid }) => uuid);
		output.push(commandLifecycle(steer, "queued"));
		output.push(mainRequest(initialModel));
		output.push({ ...successResult(prompt), modelUsage });
		output.push(commandLifecycle(prompt, "completed"));
		output.push(commandLifecycle(steer, "started"));
		output.push(initializationMessage(observed.bindings.at(-1)));
		const error = "API Error: 529 Overloaded";
		output.push(apiErrorMessage("server_error", error));
		output.push({ ...successResult(steer, error), is_error: true, modelUsage });
		output.push(commandLifecycle(steer, "completed"));
	}));
	const turn = controller.startTurn({ clientMessageId: "prompt", input: "go" });
	await waitForCondition(() => observed.inputs.length === 1);
	controller.steerTurn({ clientMessageId: "steer", input: "go further" });
	await assert.rejects(turn, {
		code: "DURE_CLAUDE_AGENT_SDK_CONTRACT",
		message: "dure_claude_agent_sdk_turn_failed",
	});
	await controller.close();
	assert.deepEqual(
		observed.events.filter(({ kind }) => kind === "context_usage").map(({ payload }) => payload),
		[{ model: initialModel, usedTokens: 901, capacityTokens: 200_000 }],
	);
});

test("context usage takes the final delta of the same main request only", async () => {
	const prepared = binding(46, null);
	const observed = observations(prepared);
	const stream = (event, parent = null) => ({
		type: "stream_event", session_id: SESSION_ID, parent_tool_use_id: parent, event,
	});
	const start = (id) => ({ type: "message_start", message: { id } });
	const delta = (output_tokens) => ({ type: "message_delta", usage: { output_tokens } });
	const beforeResult = [
		stream(start("answer")), mainRequest(), stream(start("child"), "tool"),
		stream(delta(8000), "tool"), stream({ type: "message_stop" }, "tool"),
		stream(delta(100)), stream(delta(9000), "tool"),
		stream(start("other")), stream(delta(6000)),
	];
	const controller = await createController(prepared, observed, scriptedQuery(observed, {
		assistantMessages: false, initialization: { model: apiModel }, beforeResult,
		resultPatch: { modelUsage: modelWindows },
	}));
	await controller.startTurn({ clientMessageId: "usage-stream", input: "go" });
	await controller.close();
	assert.deepEqual(
		observed.events.filter(({ kind }) => kind === "context_usage").map(({ payload }) => payload),
		[{ model: apiModel, usedTokens: 1000, capacityTokens: 200_000 }],
	);
});

test("context usage after a manual compaction uses only the reported post-compaction size", async () => {
	const prepared = binding(44, null);
	const observed = observations(prepared);
	const beforeResult = compactionMessages("manual", RECORDED_SUMMARY);
	beforeResult[0].compact_metadata.post_tokens = 11_000;
	const controller = await createController(prepared, observed, scriptedQuery(observed, {
		assistantMessages: false, initialization: { model: "opus" }, beforeResult,
		resultPatch: { modelUsage: { opus: { contextWindow: 200_000 }, small: { contextWindow: 80_000 } } },
	}));
	await controller.startTurn({ clientMessageId: "usage-compact", input: "/compact" });
	await controller.close();
	assert.deepEqual(
		observed.events.filter(({ kind }) => kind === "context_usage").map(({ payload }) => payload),
		[{ usedTokens: 11_000, capacityTokens: 200_000, model: "opus" }],
	);
});

test("a compaction is one summary event in the turn it ran in", async () => {
	const summaries = async (index, input, messages) => {
		const prepared = binding(index, null);
		const observed = observations(prepared);
		const controller = await createController(
			prepared,
			observed,
			scriptedQuery(observed, { assistantMessages: false, beforeResult: messages }),
		);
		await controller.startTurn({ clientMessageId: `compact-turn-${index}`, input });
		await controller.close();
		return observed.events
			.filter(({ kind }) => kind === "conversation_summary")
			.map(({ payload }) => payload);
	};
	const markdown = "This session is being continued.\n\nSummary:\n1. Fix the menu";
	assert.deepEqual(
		await summaries(
			40,
			"/compact keep the tests",
			compactionMessages("manual", RECORDED_SUMMARY, { typed: true }),
		),
		[
			{
				clientMessageId: "compact-turn-40",
				summary: { command: "/compact keep the tests", markdown, trigger: "manual" },
			},
		],
	);
	assert.deepEqual(
		await summaries(41, "Fix the menu", compactionMessages("auto", RECORDED_SUMMARY)),
		[{ clientMessageId: "compact-turn-41", summary: { markdown, trigger: "auto" } }],
	);
	// A synthetic message is a summary only after a boundary.
	const [, synthetic] = compactionMessages("auto", RECORDED_SUMMARY);
	assert.deepEqual(await summaries(42, "Fix the menu", [synthetic]), []);
	// One past the host's event bound keeps its beginning.
	const [long] = await summaries(
		43,
		"Fix the menu",
		compactionMessages("auto", `Summary:\n${"요약 ".repeat(40 * 1024)}`),
	);
	assert.match(long.summary.markdown, /^Summary:\n요약 .*…$/su);
	assert.ok(Buffer.byteLength(JSON.stringify(long)) <= 64 * 1024);
	// What the person told /compact may be longer than one event too.
	const [told] = await summaries(
		44,
		`/compact ${"keep ".repeat(16 * 1024)}`,
		compactionMessages("manual", RECORDED_SUMMARY, { typed: true }),
	);
	// The person's own message keeps what they told it; the summary stays.
	assert.equal(told.summary.command, "/compact");
	assert.equal(told.summary.markdown, markdown);
	assert.equal(told.summary.trigger, "manual");
	assert.ok(Buffer.byteLength(JSON.stringify(told)) <= 64 * 1024);
});

test("a result-only final answer follows a tool preamble", async () => {
	const prepared = binding(13, null);
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		scriptedQuery(observed, {
			assistantMessages: false,
			result: "final answer",
			toolPreamble: "checking first",
		}),
	);
	await controller.startTurn({ clientMessageId: "tool-result-only-turn-1", input: "check" });
	assert.deepEqual(
		observed.events.map(({ kind }) => kind),
		[
			"provider_session_initialized",
			"provider_user_message",
			"assistant_delta",
			"assistant_message_completed",
			"tool_started",
			"assistant_message_completed",
			"tool_result",
			"assistant_delta",
			"assistant_message_completed",
			"provider_turn_result",
		],
	);
	assert.deepEqual(
		observed.events.find(({ kind }) => kind === "tool_started")?.payload,
		{
			input: { file_path: "README.md" },
			name: "Read",
			parentToolUseId: null,
			providerMessageId: "message-preamble",
			toolCallId: "tool-use-1",
		},
	);
	assert.deepEqual(
		observed.events.find(({ kind }) => kind === "tool_result")?.payload,
		{
			input: { file_path: "README.md" },
			isError: false,
			name: "Read",
			output: { bytes: 11, content: "tool output" },
			parentToolUseId: null,
			providerMessageId: "message-preamble",
			toolCallId: "tool-use-1",
		},
	);
	assert.equal(observed.events.some(({ kind }) => kind === "tool_input_delta"), false);
	assert.deepEqual(
		observed.events
			.filter(({ kind }) => kind === "assistant_delta")
			.map(({ payload }) => payload.text),
		["checking first", "final answer"],
	);
	await controller.close();
});

test("a failed main-turn tool result preserves exact failure evidence", async () => {
	const prepared = binding(131, null);
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		scriptedQuery(observed, {
			result: "recovered answer",
			toolPreamble: "checking first",
			toolResultError: true,
		}),
	);
	await controller.startTurn({ clientMessageId: "tool-failed-turn-1", input: "check" });
	assert.deepEqual(
		observed.events.find(({ kind }) => kind === "tool_result")?.payload,
		{
			input: { file_path: "README.md" },
			isError: true,
			name: "Read",
			output: "read failed",
			parentToolUseId: null,
			providerMessageId: "message-preamble",
			toolCallId: "tool-use-1",
		},
	);
	await controller.close();
});

test("an empty main-turn tool result remains a completed lifecycle event", async () => {
	const prepared = binding(132, null);
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		scriptedQuery(observed, {
			toolPreamble: "checking first",
			toolResult: { omitContent: true, override: undefined },
		}),
	);
	await controller.startTurn({ clientMessageId: "tool-empty-turn-1", input: "check" });
	assert.equal(
		observed.events.find(({ kind }) => kind === "tool_result")?.payload.output,
		null,
	);
	await controller.close();
});

test("a replayed tool result cannot consume the live tool lifecycle", async () => {
	const prepared = binding(133, null);
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		scriptedQuery(observed, {
			toolPreamble: "checking first",
			toolResult: { replayBeforeLive: true },
		}),
	);
	await controller.startTurn({ clientMessageId: "tool-replay-turn-1", input: "check" });
	assert.equal(observed.events.filter(({ kind }) => kind === "tool_started").length, 1);
	assert.equal(observed.events.filter(({ kind }) => kind === "tool_result").length, 1);
	await controller.close();
});

test("a shouldQuery false tool result still completes the live tool lifecycle", async () => {
	const prepared = binding(134, null);
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		scriptedQuery(observed, {
			toolPreamble: "checking first",
			toolResult: { shouldQuery: false },
		}),
	);
	await controller.startTurn({ clientMessageId: "tool-no-query-turn-1", input: "check" });
	assert.equal(observed.events.filter(({ kind }) => kind === "tool_result").length, 1);
	await controller.close();
});

test("a malformed tool result error flag cannot become a successful lifecycle", async () => {
	const prepared = binding(135, null);
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		scriptedQuery(observed, {
			toolPreamble: "checking first",
			toolResult: { isError: "true" },
		}),
	);
	await assert.rejects(
		controller.startTurn({ clientMessageId: "tool-invalid-error-turn-1", input: "check" }),
		/dure_claude_agent_sdk_stream_failed/,
	);
	assert.equal(observed.events.some(({ kind }) => kind === "tool_result"), false);
	await controller.close();
});

test("an oversized tool input preserves lifecycle without exceeding a host event", async () => {
	const prepared = binding(136, null);
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		scriptedQuery(observed, {
			toolInput: { content: "x".repeat(DCH1_EVENT_MAX_BYTES) },
			toolPreamble: "checking first",
		}),
	);
	await controller.startTurn({ clientMessageId: "tool-large-input-turn-1", input: "check" });
	const lifecycle = observed.events.filter(({ kind }) => kind.startsWith("tool_"));
	assert.equal(lifecycle[0]?.payload.input, null);
	assert.equal(lifecycle[1]?.payload.input, null);
	for (const event of lifecycle) {
		assert.ok(
			Buffer.byteLength(
				JSON.stringify({ ...event, sequence: Number.MAX_SAFE_INTEGER }),
				"utf8",
			) <= DCH1_EVENT_MAX_BYTES,
		);
	}
	await controller.close();
});

test("combined tool input and output retain the result that fits the host event", async () => {
	const prepared = binding(137, null);
	const observed = observations(prepared);
	const output = { content: "y".repeat(40 * 1024) };
	const controller = await createController(
		prepared,
		observed,
		scriptedQuery(observed, {
			toolInput: { content: "x".repeat(40 * 1024) },
			toolPreamble: "checking first",
			toolResult: { override: output },
		}),
	);
	await controller.startTurn({ clientMessageId: "tool-combined-size-turn-1", input: "check" });
	const resultEvent = observed.events.find(({ kind }) => kind === "tool_result");
	assert.equal(resultEvent?.payload.input, null);
	assert.deepEqual(resultEvent?.payload.output, output);
	assert.ok(
		Buffer.byteLength(
			JSON.stringify({ ...resultEvent, sequence: Number.MAX_SAFE_INTEGER }),
			"utf8",
		) <= DCH1_EVENT_MAX_BYTES,
	);
	await controller.close();
});

test("an oversized tool output preserves the input and terminal lifecycle", async () => {
	const prepared = binding(138, null);
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		scriptedQuery(observed, {
			toolPreamble: "checking first",
			toolResult: {
				override: { content: "y".repeat(DCH1_EVENT_MAX_BYTES) },
			},
		}),
	);
	await controller.startTurn({ clientMessageId: "tool-large-output-turn-1", input: "check" });
	const resultEvent = observed.events.find(({ kind }) => kind === "tool_result");
	assert.deepEqual(resultEvent?.payload.input, { file_path: "README.md" });
	assert.equal(resultEvent?.payload.output, null);
	assert.ok(
		Buffer.byteLength(
			JSON.stringify({ ...resultEvent, sequence: Number.MAX_SAFE_INTEGER }),
			"utf8",
		) <= DCH1_EVENT_MAX_BYTES,
	);
	await controller.close();
});

test("the final streamed text block represents a multi-text assistant result", async () => {
	const prepared = binding(14, null);
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		scriptedQuery(observed, {
			delta: "earlier text",
			result: "final text",
			trailingText: "final text",
		}),
	);
	await controller.startTurn({ clientMessageId: "multi-block-final-turn-1", input: "check" });
	assert.deepEqual(
		observed.events
			.filter(({ kind }) => kind === "assistant_delta")
			.map(({ payload }) => payload.text),
		["earlier text", "final text"],
	);
	assert.equal(observed.events.at(-1).kind, "provider_turn_result");
	await controller.close();
});

test("an interrupt names the steers Claude dropped by the ids they were sent under", async () => {
	const prepared = binding(10, null);
	const observed = observations(prepared);
	const query = interactiveQuery(observed);
	const controller = await createController(prepared, observed, (options) => {
		const sdkQuery = query(options);
		return {
			...sdkQuery,
			async interrupt() {
				await sdkQuery.interrupt();
				const steer = observed.events.find(
					({ kind, payload }) =>
						kind === "provider_user_message" && payload.clientMessageId === "notice-steer-1",
				);
				return { cancelled: [steer.payload.providerMessageId], still_queued: [] };
			},
		};
	});
	const turn = controller.startTurn({ clientMessageId: "interrupt-message-1", input: "interrupt" });
	await waitForCondition(() => observed.inputs.length === 1);
	controller.steerTurn({ clientMessageId: "notice-steer-1", input: "Your child Run finished." });
	const receipt = await controller.interruptTurn({
		clientMessageId: "interrupt-message-1",
		interruptRequestId: "interrupt-request-1",
	});
	assert.deepEqual(receipt.cancelledClientMessageIds, ["notice-steer-1"]);
	assert.equal(receipt.cancelledMessageIds.length, 1);
	// The fake never takes the dropped steer up, so the turn is closed with
	// the Query rather than by a result.
	turn.catch(() => {});
	await controller.close();
});

test("one Query parks exact permission and question callbacks and interrupts only its active turn", async () => {
	const prepared = binding(10, null);
	const observed = observations(prepared);
	const controller = await createController(prepared, observed, interactiveQuery(observed));

	const permissionTurn = controller.startTurn({
		clientMessageId: "permission-message-1",
		input: "permission",
	});
	await waitForCondition(() =>
		observed.events.some(({ kind }) => kind === "interaction_requested"),
	);
	const permission = controller.pendingInteractions()[0];
	assert.deepEqual(
		{
			clientMessageId: permission.clientMessageId,
			input: permission.input,
			kind: permission.kind,
			toolName: permission.toolName,
			toolUseId: permission.toolUseId,
		},
		{
			clientMessageId: "permission-message-1",
			input: { file_path: "/workspace/secret.txt" },
			kind: "permission",
			toolName: "Read",
			toolUseId: "tool-use-read-1",
		},
	);
	assert.deepEqual(permission.matchedAskRule, {
		ruleContent: "/workspace/**",
		source: "projectSettings",
		toolName: "Read",
	});
	assert.deepEqual(permission.suggestions, [
		{ destination: "session", mode: "acceptEdits", type: "setMode" },
	]);
	await assert.rejects(
		controller.answerInteraction({
			clientMessageId: "permission-message-stale",
			decision: "allow",
			kind: permission.kind,
			requestId: permission.requestId,
		}),
		/dure_claude_agent_sdk_interaction_identity_mismatch/u,
	);
	await assert.rejects(
		controller.answerInteraction({
			clientMessageId: permission.clientMessageId,
			kind: "question",
			requestId: permission.requestId,
		}),
		/dure_claude_agent_sdk_interaction_identity_mismatch/u,
	);
	await controller.answerInteraction({
		clientMessageId: permission.clientMessageId,
		decision: "allow",
		kind: permission.kind,
		requestId: permission.requestId,
	});
	await permissionTurn;
	assert.deepEqual(observed.interactionResults[0], { behavior: "allow" });

	const questionTurn = controller.startTurn({
		clientMessageId: "question-message-1",
		input: "question",
	});
	await waitForCondition(() => controller.pendingInteractions().length === 1);
	const question = controller.pendingInteractions()[0];
	assert.equal(question.kind, "question");
	assert.equal(question.input.questions[0].question, "Which database should we use?");
	assert.equal(question.input.questions[0].allowOther, true);
	await controller.answerInteraction({
		answers: { "Which database should we use?": "SQLite" },
		clientMessageId: question.clientMessageId,
		kind: question.kind,
		requestId: question.requestId,
	});
	await questionTurn;
	assert.deepEqual(observed.interactionResults[1], {
		behavior: "allow",
		updatedInput: {
			answers: { "Which database should we use?": "SQLite" },
			questions: [
				{
					header: "Database",
					multiSelect: false,
					options: [
						{ description: "Use the local database", label: "SQLite" },
						{ description: "Use the server database", label: "Postgres" },
					],
					question: "Which database should we use?",
				},
			],
		},
	});

	const deniedTurn = controller.startTurn({
		clientMessageId: "denied-permission-message-1",
		input: "permission",
	});
	await waitForCondition(() => controller.pendingInteractions().length === 1);
	const deniedPermission = controller.pendingInteractions()[0];
	await controller.answerInteraction({
		clientMessageId: deniedPermission.clientMessageId,
		decision: "deny",
		interrupt: false,
		kind: deniedPermission.kind,
		message: "Not in this turn",
		requestId: deniedPermission.requestId,
	});
	await deniedTurn;
	assert.deepEqual(observed.interactionResults[2], {
		behavior: "deny",
		interrupt: false,
		message: "Not in this turn",
	});

	const interruptedTurn = controller.startTurn({
		clientMessageId: "interrupt-message-1",
		input: "interrupt",
	});
	await waitForCondition(() => observed.inputs.length === 4);
	assert.deepEqual(
		await controller.interruptTurn({
			clientMessageId: "interrupt-message-1",
			interruptRequestId: "direct-interrupt-request-1",
		}),
		{
			cancelledClientMessageIds: [],
			cancelledMessageIds: [],
			receiptAvailable: true,
			stillQueuedMessageIds: ["queued-user-message-1"],
		},
	);
	await interruptedTurn;
	assert.equal(observed.interruptCalls, 1);
	assert.deepEqual(controller.pendingInteractions(), []);
	await assert.rejects(
		controller.answerInteraction({
			clientMessageId: permission.clientMessageId,
			decision: "allow",
			kind: permission.kind,
			requestId: permission.requestId,
		}),
		/dure_claude_agent_sdk_interaction_stale/u,
	);
	await controller.close();
});

test("declining AskUserQuestion denies only its exact pending callback", async () => {
	const prepared = binding(15, null);
	const observed = observations(prepared);
	const controller = await createController(prepared, observed, interactiveQuery(observed));
	const turn = controller.startTurn({
		clientMessageId: "declined-question-message-1",
		input: "question",
	});
	await waitForCondition(() => controller.pendingInteractions().length === 1);
	const question = controller.pendingInteractions()[0];

	await controller.answerInteraction({
		clientMessageId: question.clientMessageId,
		decision: "deny",
		kind: question.kind,
		requestId: question.requestId,
	});
	await turn;

	assert.deepEqual(observed.interactionResults, [
		{ behavior: "deny", message: "Denied by user" },
	]);
	assert.deepEqual(controller.pendingInteractions(), []);
	await controller.close();
});

test("SDK cancellation clears the exact pending callback and makes later answers stale", async () => {
	const prepared = binding(11, null);
	const observed = observations(prepared);
	const controller = await createController(prepared, observed, interactiveQuery(observed));
	const turn = controller.startTurn({
		clientMessageId: "cancelled-permission-message-1",
		input: "permission",
	});
	await waitForCondition(() => controller.pendingInteractions().length === 1);
	const request = controller.pendingInteractions()[0];
	observed.interactionAbortControllers[0].abort("sdk_cancelled");
	await assert.rejects(turn, /dure_claude_agent_sdk_stream_failed/u);
	assert.deepEqual(controller.pendingInteractions(), []);
	assert.equal(
		observed.events.some(
			({ kind, payload }) =>
				kind === "interaction_cancelled" && payload.requestId === request.requestId,
		),
		true,
	);
	await assert.rejects(
		controller.answerInteraction({
			clientMessageId: request.clientMessageId,
			decision: "allow",
			kind: request.kind,
			requestId: request.requestId,
		}),
		/dure_claude_agent_sdk_interaction_stale/u,
	);
	await controller.close();
});

test("large UTF-8 stream deltas are split into bounded lossless events", async () => {
	const prepared = binding(2, null);
	const observed = observations(prepared);
	const delta = "가나다🙂".repeat(8_000);
	const controller = await createController(prepared, observed, scriptedQuery(observed, { delta }));
	await controller.startTurn({ clientMessageId: "large-delta-1", input: "stream" });
	const deltas = observed.events.filter(({ kind }) => kind === "assistant_delta");
	assert.ok(deltas.length > 1);
	assert.equal(deltas.map(({ payload }) => payload.text).join(""), delta);
	for (const event of deltas) {
		assert.ok(Buffer.byteLength(JSON.stringify(event), "utf8") < 32 * 1024);
	}
	await controller.close();
});

test("provider failures reject only the active turn and keep Claude's words off the event stream", async () => {
	const prepared = binding(3, null);
	const observed = observations(prepared);
	const words = "internal-failure-words-for-the-turn";
	const controller = await createController(
		prepared,
		observed,
		scriptedQuery(observed, { resultError: words }),
	);
	await assert.rejects(
		controller.startTurn({ clientMessageId: "failed-turn-1", input: "fail" }),
		(error) =>
			/dure_claude_agent_sdk_turn_failed/u.test(error.message) &&
			error.providerCause.message === `provider failed with ${words}`,
	);
	// Only the failed turn carries them, through the host's turn_failed.
	assert.equal(JSON.stringify(observed.events).includes(words), false);
	assert.deepEqual(observed.events.map(({ kind }) => kind), [
		"provider_session_initialized",
		"provider_user_message",
		"provider_turn_result",
	]);
	assert.equal(observed.events.at(-1).payload.isError, true);
	await controller.close();
});

test("the relay boundary rejects SDK attempts to replace prepared credential state", async () => {
	const prepared = binding(4, null);
	const observed = observations(prepared);
	const query = ({ options }) => {
		options.spawnClaudeCodeProcess({
			args: [],
			command: options.pathToClaudeCodeExecutable,
			cwd: options.cwd,
			env: { ...options.env, CLAUDE_CONFIG_DIR: "/credentials/wrong-profile" },
			signal: new AbortController().signal,
		});
		throw new Error("query_must_not_continue_after_invalid_spawn");
	};
	await assert.rejects(
		createController(prepared, observed, query),
		/dure_claude_agent_sdk_spawn_environment_mismatch/u,
	);
	assert.equal(observed.children.length, 0);
});

test("the relay boundary admits only bounded SDK trace context", async () => {
	const prepared = binding(9, null);
	const accepted = observations(prepared);
	const traceparent = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
	const controller = await createController(
		prepared,
		accepted,
		scriptedQuery(accepted, { spawnEnvironment: { TRACEPARENT: traceparent } }),
	);
	assert.equal(accepted.spawnOptions[0].env.TRACEPARENT, traceparent);
	await controller.close();

	const rejected = observations(prepared);
	await assert.rejects(
		createController(
			prepared,
			rejected,
			scriptedQuery(rejected, { spawnEnvironment: { TRACESTATE: "x".repeat(4_097) } }),
		),
		/dure_claude_agent_sdk_spawn_environment_invalid/u,
	);
	assert.equal(rejected.children.length, 0);
});

test("the relay boundary admits the SDK's own runtime flags only at their fixed values", async () => {
	const prepared = binding(10, null);
	const flags = {
		BUN_ENABLE_CRASH_REPORTING: "0",
		CLAUDE_CODE_SDK_READS_SESSION_STATE: "1",
		CLAUDE_CODE_SDK_READS_STARTUP_MARKS: "1",
	};
	const accepted = observations(prepared);
	const controller = await createController(
		prepared,
		accepted,
		scriptedQuery(accepted, { spawnEnvironment: flags }),
	);
	assert.deepEqual(
		Object.fromEntries(
			Object.keys(flags).map((key) => [key, accepted.spawnOptions[0].env[key]]),
		),
		flags,
	);
	await controller.close();

	for (const spawnEnvironment of [
		{ BUN_ENABLE_CRASH_REPORTING: "1" },
		{ CLAUDE_CODE_SDK_READS_SESSION_STATE: "0" },
		{ CLAUDE_CODE_SDK_UNKNOWN_FLAG: "1" },
	]) {
		const rejected = observations(prepared);
		await assert.rejects(
			createController(prepared, rejected, scriptedQuery(rejected, { spawnEnvironment })),
			/dure_claude_agent_sdk_spawn_environment_mismatch/u,
		);
		assert.equal(rejected.children.length, 0);
	}
});

test("parallel Query bindings retain distinct credential environments without shared mutation", async () => {
	const prepared = [binding(7, null), binding(8, null)];
	const observed = prepared.map((value) => observations(value));
	const byRuntime = new Map(
		prepared.map((value, index) => [value.identity.runtimeGeneration, observed[index]]),
	);
	const byCredential = new Map(
		prepared.map((value, index) => [value.env.DURE_CREDENTIAL_SENTINEL, observed[index]]),
	);
	const sharedValueBefore = process.env.DURE_CREDENTIAL_SENTINEL;
	const factory = createClaudeAgentSdkQueryFactory({
		claudeCodeVersion: CLAUDE_CODE_VERSION,
		createRelaySpawner: (configuration) =>
			createRelaySpawnerProbe(byRuntime.get(configuration.identity.runtimeGeneration))(
				configuration,
			),
		runtimeArtifact,
		sdkVersion: SDK_VERSION,
		startup: ({ options }) =>
			scriptedStartup(
				scriptedQuery(byCredential.get(options.env.DURE_CREDENTIAL_SENTINEL)),
			)({ options }),
	});
	const controllers = await Promise.all(
		prepared.map((value, index) =>
			factory({
				binding: value,
				emit: (kind, payload) => observed[index].events.push({ kind, payload }),
				ownTurn: ownTurnRecorder(observed[index]),
				signal: new AbortController().signal,
				terminal: (terminalValue) => observed[index].terminals.push(terminalValue),
			}),
		),
	);
	assert.equal(observed[0].spawnOptions[0].env.CLAUDE_CONFIG_DIR, "/credentials/claude-7");
	assert.equal(observed[1].spawnOptions[0].env.CLAUDE_CONFIG_DIR, "/credentials/claude-8");
	assert.equal(observed[0].spawnOptions[0].env.DURE_CREDENTIAL_SENTINEL, "profile-7");
	assert.equal(observed[1].spawnOptions[0].env.DURE_CREDENTIAL_SENTINEL, "profile-8");
	assert.equal(process.env.DURE_CREDENTIAL_SENTINEL, sharedValueBefore);
	await Promise.all(controllers.map((controller) => controller.close()));
});

test("host abort reaches the SDK controller and invalidation closes exactly once", async () => {
	const prepared = binding(5, null);
	const observed = observations(prepared);
	const hostAbort = new AbortController();
	const factory = createClaudeAgentSdkQueryFactory({
		claudeCodeVersion: CLAUDE_CODE_VERSION,
		createRelaySpawner: createRelaySpawnerProbe(observed),
		runtimeArtifact,
		sdkVersion: SDK_VERSION,
		startup: scriptedStartup(scriptedQuery(observed)),
	});
	const controller = await factory({
		binding: prepared,
		emit: (kind, payload) => observed.events.push({ kind, payload }),
		ownTurn: ownTurnRecorder(observed),
		signal: hostAbort.signal,
		terminal: (value) => observed.terminals.push(value),
	});
	assert.equal(observed.queryOptions[0].abortController.signal.aborted, false);
	hostAbort.abort("host_failed");
	assert.equal(observed.queryOptions[0].abortController.signal.aborted, true);
	await controller.invalidate("host_failed");
	await controller.invalidate("host_failed");
	assert.equal(observed.closeCalls, 1);
	// The relay is told once why the host ends the session.
	assert.deepEqual(observed.children[0].hostFailures, ["host_failed"]);
});

test("a planned close names no host failure to the relay", async () => {
	const prepared = binding(5, null);
	const observed = observations(prepared);
	const controller = await createController(prepared, observed, scriptedQuery(observed));
	await controller.close();
	assert.equal(observed.closeCalls, 1);
	assert.deepEqual(observed.children[0].hostFailures, []);
});

// A switch or an idle stop closes the query, and Claude Code exits 1 on it
// (#2790): the session ends as planned. A close on Dure's own failure keeps
// the status Claude Code exited with.
test("a close the host asked for ends as closed, whatever status Claude Code exits with", async () => {
	for (const [end, expected] of [
		[(controller) => controller.close(), { reason: "closed" }],
		[(controller) => controller.invalidate("host_failed"), { code: 1, signal: null }],
	]) {
		const prepared = binding(5, null);
		const observed = observations(prepared);
		const controller = await createController(
			prepared,
			observed,
			scriptedQuery(observed, { closeExit: [1, null] }),
		);
		await end(controller);
		assert.deepEqual(observed.terminals, [expected]);
	}
});

function spawnFakeClaude({ command, args }, options, throughNode = windows) {
	if (!throughNode) return spawn(command, args, options);
	// Keep stdin free for the SDK protocol while Node runs the installed script.
	return spawn(process.execPath, [
		"--input-type=module", "-e", fs.readFileSync(command, "utf8"), "--", command, ...args,
	], options);
}

test("Node can run the installed fixture bytes with a version argument and stdin available", async () => {
	const child = spawnFakeClaude({ command: runtimeDescriptor.executablePath, args: ["--version"] },
		{ stdio: ["pipe", "pipe", "inherit"] }, true);
	const output = [];
	child.stdout.on("data", (chunk) => output.push(chunk));
	assert.equal(await new Promise((resolve) => child.once("close", resolve)), 0);
	assert.equal(Buffer.concat(output).toString().trim(), `${CLAUDE_CODE_VERSION} (Claude Code)`);
});

// Once without settings, once with the managed memory folder, and once with
// launch feature settings (such as Code Mode), which go to Claude in the
// initialize request and must be confirmed there.
for (const [name, extraBinding] of [
	["", {}],
	[" with its settings over stdin", { autoMemoryDirectory: "/private/tmp/dure-fake-agent-sdk-memory" }],
	[
		" with launch feature settings over stdin",
		{
			autoMemoryDirectory: "/private/tmp/dure-fake-agent-sdk-memory",
			launchSettings: { env: { CLAUDE_CODE_EXPERIMENTAL_CODE_MODE: "1" } },
		},
	],
]) test(`the pinned SDK consumes a persistent fake stream-json CLI without network access${name}`, async () => {
	const runtime = await loadPinnedClaudeSdkRuntime();
	const executable = path.resolve(
		path.dirname(fileURLToPath(import.meta.url)),
		"../../tests/fixtures/fake-claude-agent-sdk-cli",
	);
	const prepared = Object.freeze({
		...binding(6, null),
		...extraBinding,
		cwd: process.cwd(),
		env: Object.freeze({
			CLAUDE_CONFIG_DIR: "/private/tmp/dure-fake-agent-sdk-config",
			HOME: process.env.HOME ?? "/private/tmp",
			PATH: process.env.PATH ?? "/usr/bin:/bin",
		}),
		process: Object.freeze({
			...binding(6, null).process,
			command: executable,
		}),
	});
	const observed = observations(prepared);
	let stderr = "";
	const factory = createClaudeAgentSdkQueryFactory({
		claudeCodeVersion: runtime.metadata.claudeCodeVersion,
		createRelaySpawner: () => (options) => {
			const child = spawnFakeClaude(options, {
				cwd: options.cwd,
				env: options.env,
				shell: false,
				stdio: ["pipe", "pipe", "pipe"],
			});
			child.stderr.setEncoding("utf8");
			child.stderr.on("data", (chunk) => {
				stderr += chunk;
			});
			// A plain child has no relay to tell why the host ends it.
			child.recordHostFailure = () => {};
			return child;
		},
		runtimeArtifact,
		sdkVersion: runtime.metadata.sdkVersion,
		startup: runtime.startup,
	});
	let controller;
	try {
		controller = await factory({
			binding: prepared,
			emit: (kind, payload) => observed.events.push({ kind, payload }),
			ownTurn: ownTurnRecorder(observed),
		ownTurn: ownTurnRecorder(observed),
			signal: new AbortController().signal,
			terminal: (value) => observed.terminals.push(value),
		});
	} catch (error) {
		throw new Error(`pinned_sdk_fake_cli_bind_failed:${error.message}:stderr=${stderr}`, {
			cause: error,
		});
	}
	const result = await controller.startTurn({
		clientMessageId: "pinned-sdk-fake-cli-message-1",
		input: "hello",
	});
	assert.equal(result.providerSessionId, "99999999-8888-4777-8666-555555555555");
	assert.equal(
		observed.events.find(({ kind }) => kind === "assistant_delta").payload.text,
		"sdk-echo:hello",
	);
	await controller.close();
	assert.equal(stderr, "");
});

test("through the pinned SDK, a message the driver cannot follow ends the session with its reason", async () => {
	const runtime = await loadPinnedClaudeSdkRuntime();
	const executable = path.resolve(
		path.dirname(fileURLToPath(import.meta.url)),
		"../../tests/fixtures/fake-claude-agent-sdk-cli",
	);
	const prepared = Object.freeze({
		...binding(7, null),
		cwd: process.cwd(),
		env: Object.freeze({
			CLAUDE_CONFIG_DIR: "/private/tmp/dure-fake-agent-sdk-config",
			HOME: process.env.HOME ?? "/private/tmp",
			PATH: process.env.PATH ?? "/usr/bin:/bin",
		}),
		process: Object.freeze({ ...binding(7, null).process, command: executable }),
	});
	const observed = observations(prepared);
	const hostFailures = [];
	const factory = createClaudeAgentSdkQueryFactory({
		claudeCodeVersion: runtime.metadata.claudeCodeVersion,
		createRelaySpawner: () => (options) => {
			const child = spawnFakeClaude(options, {
				cwd: options.cwd,
				env: options.env,
				shell: false,
				stdio: ["pipe", "pipe", "ignore"],
			});
			child.recordHostFailure = (reason) => hostFailures.push(reason);
			return child;
		},
		runtimeArtifact,
		sdkVersion: runtime.metadata.sdkVersion,
		startup: runtime.startup,
	});
	const controller = await factory({
		binding: prepared,
		emit: (kind, payload) => observed.events.push({ kind, payload }),
		ownTurn: ownTurnRecorder(observed),
		signal: new AbortController().signal,
		terminal: (value) => observed.terminals.push(value),
	});
	await controller.startTurn({
		clientMessageId: "pinned-sdk-invalid-message-1",
		input: "invalid-message-after-turn",
	});
	await waitForCondition(() => observed.terminals.length === 1);
	const reason = "sdk_stream_failed:assistant_content_invalid";
	assert.deepEqual(observed.terminals, [{ reason }]);
	assert.deepEqual(hostFailures, [reason]);
});

// A child as the relay hands one to the host. The relay sends the end of
// Claude's output and its exit only once the host has taken the last bytes
// before them, so they reach the host in a later turn of its event loop than
// those bytes. `hold()` keeps back what Claude writes from then on, and once
// Claude has exited it is handed over in the closest order the relay allows:
// the bytes in one turn of the loop, the end and the exit in the next.
class RelayShapedChild extends EventEmitter {
	#held;

	constructor(options) {
		super();
		const claude = spawnFakeClaude(options, {
			cwd: options.cwd,
			env: options.env,
			shell: false,
			stdio: ["pipe", "pipe", "ignore"],
		});
		this.stdin = claude.stdin;
		this.stdout = new Readable({ read() {} });
		this.killed = false;
		this.exitCode = null;
		this.signalCode = null;
		this.kill = (signal) => {
			this.killed = true;
			return claude.kill(signal);
		};
		let ended = false;
		let exit;
		const end = () => {
			this.stdout.push(null);
			[this.exitCode, this.signalCode] = exit;
			this.emit("exit", ...exit);
		};
		const settle = () => {
			if (!ended || exit === undefined) return;
			if (!this.#held?.length) {
				setImmediate(end);
				return;
			}
			setImmediate(() => {
				this.stdout.push(Buffer.concat(this.#held));
				setImmediate(end);
			});
		};
		claude.stdout.on("data", (chunk) => {
			if (this.#held) this.#held.push(chunk);
			else this.stdout.push(chunk);
		});
		claude.stdout.on("end", () => {
			ended = true;
			settle();
		});
		claude.on("exit", (code, signal) => {
			exit = [code, signal];
			settle();
		});
		claude.on("error", (error) => this.emit("error", error));
	}

	hold() {
		this.#held = [];
	}

	// A plain child has no relay to tell why the host ends it.
	recordHostFailure() {}
}

// #3633: a message is given again only when its turn holds the exit status
// of Claude's process and nothing of Claude's. So what Claude wrote in its
// last moment is in the journal before that exit: here its whole answer and
// the end of its turn, which a turn the exit had cut would lack.
test(
	"through the pinned SDK, what Claude wrote last is in its turn when its exit follows at once",
	{ timeout: 10_000 },
	async () => {
		const runtime = await loadPinnedClaudeSdkRuntime();
		const executable = path.resolve(
			path.dirname(fileURLToPath(import.meta.url)),
			"../../tests/fixtures/fake-claude-agent-sdk-cli",
		);
		const prepared = Object.freeze({
			...binding(8, null),
			cwd: process.cwd(),
			env: Object.freeze({
				CLAUDE_CONFIG_DIR: path.join(runtimeFixtureRoot, "claude-config"),
				HOME: process.env.HOME ?? os.tmpdir(),
				PATH: process.env.PATH ?? "/usr/bin:/bin",
			}),
			process: Object.freeze({ ...binding(8, null).process, command: executable }),
			// A first launch: the host is given no session of Claude's to resume.
			providerSessionId: undefined,
		});
		let child;
		const host = createSharedClaudeSdkHost({
			hostGeneration: "host-last-output",
			createQuery: createClaudeAgentSdkQueryFactory({
				claudeCodeVersion: runtime.metadata.claudeCodeVersion,
				createRelaySpawner: () => (options) => {
					child = new RelayShapedChild(options);
					return child;
				},
				runtimeArtifact,
				sdkVersion: runtime.metadata.sdkVersion,
				startup: runtime.startup,
			}),
			readHistory: async () => ({ items: [], status: "complete" }),
		});
		const client = host.attach({
			hostGeneration: host.hostGeneration,
			clientGeneration: "first",
		});
		await client.bind(prepared);
		child.hold();
		client.startTurn(prepared.identity, {
			clientMessageId: "pinned-sdk-last-output-1",
			input: "exit-after-turn",
		});
		const journal = () => client.replay(prepared.identity, 0).events;
		await waitForCondition(() => journal().at(-1)?.kind === "query_exited");
		const events = journal();
		assert.equal(
			events.find(({ kind }) => kind === "assistant_delta").payload.text,
			"sdk-echo:exit-after-turn",
		);
		assert.deepEqual(
			events.slice(-2).map(({ kind, payload }) => [kind, payload.clientMessageId ?? payload]),
			[
				["turn_completed", "pinned-sdk-last-output-1"],
				["query_exited", { code: 0, signal: null }],
			],
		);
		client.detach();
	},
);

// What the pinned CLI reports for each uuid-stamped prompt it queues: queued
// on arrival, started once folded into the running turn or begun as a turn
// of its own, completed after the turn that answered it.
function commandLifecycle(commandUuid, state, fields = {}) {
	return {
		command_uuid: commandUuid,
		session_id: SESSION_ID,
		state,
		type: "command_lifecycle",
		uuid: "abababab-cdcd-4efe-8a0a-121212121212",
		...fields,
	};
}

// A Query whose CLI hands every prompt it reads to `onInput`, so a test
// scripts what Claude emits around steers.
function steeredQuery(observed, onInput) {
	return ({ prompt, options }) => {
		observed.queryOptions.push(options);
		const output = new AsyncQueue();
		const child = options.spawnClaudeCodeProcess({
			args: [],
			command: options.pathToClaudeCodeExecutable,
			cwd: options.cwd,
			env: options.env,
			signal: new AbortController().signal,
		});
		let closed = false;
		queueMicrotask(() => output.push(initializationMessage(observed.bindings.at(-1))));
		void (async () => {
			for await (const message of prompt) {
				observed.inputs.push(message);
				onInput(output, observed.inputs);
			}
		})().catch((error) => output.fail(error));
		return {
			[Symbol.asyncIterator]() {
				return output;
			},
			close() {
				if (closed) return;
				closed = true;
				observed.closeCalls += 1;
				child.exit(0, null);
				output.close();
			},
			async interrupt() {
				observed.interruptCalls += 1;
				return undefined;
			},
		};
	};
}

test("a mid-turn steer rides the same streaming input into the running turn", async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		steeredQuery(observed, (output, inputs) => {
			// Hold the turn open until the steer arrives; Claude folds it in at
			// the next tool boundary and finishes once.
			if (inputs.length < 2) return;
			const steer = inputs[1].uuid;
			output.push(commandLifecycle(steer, "queued"));
			output.push(commandLifecycle(steer, "started"));
			pushAssistantMessage(output, {
				delta: "steered answer",
				providerMessageId: "message-1",
			});
			output.push(commandLifecycle(steer, "completed"));
			output.push(successResult(inputs[0].uuid, "steered answer"));
		}),
	);

	assert.throws(
		() =>
			controller.steerTurn({
				clientMessageId: "12345678-1234-4234-8234-123456789abd",
				input: "too soon",
			}),
		/dure_claude_agent_sdk_turn_not_running/u,
	);

	const turn = controller.startTurn({
		clientMessageId: "12345678-1234-4234-8234-123456789abc",
		input: "start the work",
	});
	await waitForCondition(() => observed.inputs.length === 1);
	controller.steerTurn({
		clientMessageId: "12345678-1234-4234-8234-123456789abd",
		input: "actually target the tests",
	});
	const result = await turn;
	assert.equal(result.stopReason, "end_turn");
	assert.equal(observed.inputs.length, 2);
	assert.deepEqual(observed.inputs[1].message, {
		content: [{ text: "actually target the tests", type: "text" }],
		role: "user",
	});
	assert.match(
		observed.inputs[1].uuid,
		/^[0-9a-f]{8}-[0-9a-f]{4}-8[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/u,
	);
	assert.notEqual(observed.inputs[1].uuid, observed.inputs[0].uuid);

	assert.throws(
		() =>
			controller.steerTurn({
				clientMessageId: "12345678-1234-4234-8234-123456789abe",
				input: "after the turn ended",
			}),
		/dure_claude_agent_sdk_turn_not_running/u,
	);
	// Each prompt the provider received is reported with the uuid it was sent
	// with, which is the id the provider records it under. Refused steers are
	// not.
	assert.deepEqual(
		observed.events
			.filter(({ kind }) => kind === "provider_user_message")
			.map(({ payload }) => payload),
		[
			{
				clientMessageId: "12345678-1234-4234-8234-123456789abc",
				providerMessageId: observed.inputs[0].uuid,
			},
			{
				clientMessageId: "12345678-1234-4234-8234-123456789abd",
				providerMessageId: observed.inputs[1].uuid,
			},
		],
	);
	await controller.close();
});

test("a steer Claude answers in a turn of its own keeps the host turn open for it", async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		steeredQuery(observed, (output, inputs) => {
			if (inputs.length === 1) return;
			const message = inputs.at(-1).uuid;
			if (inputs.length > 2) {
				pushAssistantMessage(output, { delta: "next answer", providerMessageId: "message-3" });
				output.push(successResult(message, "next answer"));
				return;
			}
			// The steer arrived after the turn's last tool boundary, as the
			// pinned CLI shows: Claude queues it, ends the turn, then answers
			// it in a turn of its own under the steer's uuid.
			const prompt = inputs[0].uuid;
			output.push(commandLifecycle(message, "queued"));
			pushAssistantMessage(output, { delta: "first answer", providerMessageId: "message-1" });
			output.push(successResult(prompt, "first answer"));
			output.push(commandLifecycle(prompt, "completed"));
			output.push(commandLifecycle(message, "started"));
			output.push(initializationMessage(observed.bindings.at(-1)));
			pushAssistantMessage(output, { delta: "steered answer", providerMessageId: "message-2" });
			output.push({ ...successResult(message, "steered answer"), duration_ms: 22 });
			output.push(commandLifecycle(message, "completed"));
		}),
	);

	const turn = controller.startTurn({
		clientMessageId: "late-steer-message-1",
		input: "write about the sea",
	});
	await waitForCondition(() => observed.inputs.length === 1);
	controller.steerTurn({ clientMessageId: "late-steer-message-2", input: "also say banana" });
	const result = await turn;
	assert.equal(result.durationMs, 22, "the turn ends once Claude has answered the steer");
	assert.equal(result.sdkUserMessageId, observed.inputs[0].uuid);
	assert.deepEqual(observed.terminals, [], "the steer's own result is not a stream failure");
	assert.equal(observed.closeCalls, 0);
	assert.equal(observed.children[0].killed, false);
	assert.deepEqual(
		observed.events
			.filter(({ kind }) => kind === "provider_turn_result")
			.map(({ payload }) => payload.durationMs),
		[22],
	);
	assert.deepEqual(
		observed.events
			.filter(({ kind }) => kind === "assistant_delta")
			.map(({ payload }) => payload.text),
		["first answer", "steered answer"],
	);
	assert.deepEqual(
		observed.events
			.filter(({ kind, payload }) => kind === "provider_event" && payload.type === "result")
			.map(({ payload }) => payload),
		[
			{
				answered: ["late-steer-message-1"],
				failed: false,
				subtype: "success",
				type: "result",
			},
		],
		"the result in the middle names the message it answers",
	);

	const next = await controller.startTurn({ clientMessageId: "late-steer-message-3", input: "hello" });
	assert.equal(next.sdkUserMessageId, observed.inputs[2].uuid);
	assert.deepEqual(observed.terminals, []);
	await controller.close();
});

test("a result naming a steer settles just that prompt even without a started event", async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		steeredQuery(observed, (output, inputs) => {
			if (inputs.length === 3) {
				const [prompt, first, last] = inputs.map(({ uuid }) => uuid);
				output.push(commandLifecycle(first, "queued"));
				output.push(commandLifecycle(last, "queued"));
				output.push(successResult(prompt, "initial answer"));
				output.push(successResult(first, "first answer"));
				output.push({ ...successResult(last, "last answer"), duration_ms: 33 });
			} else if (inputs.length === 4) {
				output.push(successResult(inputs[3].uuid, "next answer"));
			}
		}),
	);
	const turn = controller.startTurn({ clientMessageId: "original", input: "work" });
	await waitForCondition(() => observed.inputs.length === 1);
	controller.steerTurn({ clientMessageId: "first", input: "one" });
	controller.steerTurn({ clientMessageId: "last", input: "two" });
	await waitForCondition(() => observed.events.filter(({ kind, payload }) =>
		kind === "provider_turn_result" || (kind === "provider_event" && payload.type === "result"),
	).length === 3);
	assert.deepEqual(
		observed.events
			.filter(({ kind, payload }) => kind === "provider_event" && payload.type === "result")
			.map(({ payload }) => payload.answered),
		[["original"], ["first"]],
	);
	assert.deepEqual(turnResults(observed), [[observed.inputs[0].uuid, 33]]);
	assert.equal((await turn).durationMs, 33);
	const next = await controller.startTurn({ clientMessageId: "next", input: "queued" });
	assert.equal(next.sdkUserMessageId, observed.inputs[3].uuid);
	assert.equal(observed.inputs.length, 4);
	assert.deepEqual(observed.terminals, []);
	await controller.close();
});

test("a result in the middle of a turn says that it failed at its message", async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		steeredQuery(observed, (output, inputs) => {
			if (inputs.length < 2) return;
			const [prompt, steer] = inputs.map(({ uuid }) => uuid);
			output.push(commandLifecycle(steer, "queued"));
			pushAssistantMessage(output, { delta: "let me look", providerMessageId: "message-1" });
			output.push({ ...successResult(prompt, "API Error: 529 Overloaded"), is_error: true });
			output.push(commandLifecycle(steer, "started"));
			pushAssistantMessage(output, { delta: "steered answer", providerMessageId: "message-2" });
			output.push(successResult(steer, "steered answer"));
		}),
	);
	const turn = controller.startTurn({ clientMessageId: "failed-first", input: "go" });
	await waitForCondition(() => observed.inputs.length === 1);
	controller.steerTurn({ clientMessageId: "steer-after-it", input: "go further" });
	await turn;
	assert.deepEqual(
		observed.events
			.filter(({ kind, payload }) => kind === "provider_event" && payload.type === "result")
			.map(({ payload }) => payload),
		[{ answered: ["failed-first"], failed: true, subtype: "success", type: "result" }],
	);
	await controller.close();
});

test("a prompt folded into a turn of Claude's own is named by that turn's result", async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		steeredQuery(observed, (output, inputs) => {
			if (inputs.length < 3) return;
			const [folded, second, third] = inputs.map(({ uuid }) => uuid);
			for (const prompt of [folded, second, third]) output.push(commandLifecycle(prompt, "queued"));
			output.push(commandLifecycle(folded, "started"));
			pushOwnTurn(output, observed.bindings.at(-1), "answered inside Claude's turn");
			output.push(commandLifecycle(second, "started"));
			pushAssistantMessage(output, { delta: "second answer", providerMessageId: "message-2" });
			output.push(successResult(second, "second answer"));
			output.push(commandLifecycle(third, "started"));
			pushAssistantMessage(output, { delta: "third answer", providerMessageId: "message-3" });
			output.push(successResult(third, "third answer"));
		}),
	);
	const turn = controller.startTurn({ clientMessageId: "folded", input: "go" });
	await waitForCondition(() => observed.inputs.length === 1);
	controller.steerTurn({ clientMessageId: "second", input: "go further" });
	controller.steerTurn({ clientMessageId: "third", input: "and further" });
	await turn;
	assert.deepEqual(
		observed.events
			.filter(({ kind, payload }) => kind === "provider_event" && payload.type === "result")
			.map(({ payload }) => payload.answered),
		[["folded"], ["second"]],
	);
	await controller.close();
});

test("a /compact steered into a running turn is the command of the summary that answers it", async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		steeredQuery(observed, (output, inputs) => {
			if (inputs.length < 2) return;
			// As the pinned CLI does: the turn ends, then Claude runs the
			// queued /compact under its own uuid.
			const [prompt, steer] = inputs.map(({ uuid }) => uuid);
			output.push(commandLifecycle(steer, "queued"));
			pushAssistantMessage(output, { delta: "first answer", providerMessageId: "message-1" });
			output.push(successResult(prompt, "first answer"));
			output.push(commandLifecycle(prompt, "completed"));
			output.push(commandLifecycle(steer, "started"));
			for (const message of compactionMessages("manual", RECORDED_SUMMARY, { typed: true })) {
				output.push(message);
			}
			output.push({ ...successResult(steer, ""), duration_ms: 22 });
			output.push(commandLifecycle(steer, "completed"));
		}),
	);
	const turn = controller.startTurn({ clientMessageId: "steer-compact-1", input: "Fix the menu" });
	await waitForCondition(() => observed.inputs.length === 1);
	controller.steerTurn({ clientMessageId: "steer-compact-2", input: "/compact keep the tests" });
	await turn;
	assert.deepEqual(
		observed.events
			.filter(({ kind }) => kind === "conversation_summary")
			.map(({ payload }) => payload),
		[
			{
				clientMessageId: "steer-compact-2",
				summary: {
					command: "/compact keep the tests",
					markdown: "This session is being continued.\n\nSummary:\n1. Fix the menu",
					trigger: "manual",
				},
			},
		],
	);
	await controller.close();
});

test("steers that reach Claude after it ended the turn are answered inside that turn", async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		steeredQuery(observed, (output, inputs) => {
			if (inputs.length < 3) return;
			// Claude had already ended the turn when both steers arrived. It
			// queues them, takes them up together and answers under the last.
			const [prompt, first, second] = inputs.map(({ uuid }) => uuid);
			output.push(successResult(prompt, "first answer"));
			for (const steer of [first, second]) output.push(commandLifecycle(steer, "queued"));
			for (const steer of [first, second]) output.push(commandLifecycle(steer, "started"));
			pushAssistantMessage(output, { delta: "both answered", providerMessageId: "message-2" });
			output.push({ ...successResult(second, "both answered"), duration_ms: 33 });
		}),
	);

	const turn = controller.startTurn({ clientMessageId: "race-steer-message-1", input: "go" });
	await waitForCondition(() => observed.inputs.length === 1);
	controller.steerTurn({ clientMessageId: "race-steer-message-2", input: "first steer" });
	controller.steerTurn({ clientMessageId: "race-steer-message-3", input: "second steer" });
	const result = await turn;
	assert.equal(result.durationMs, 33);
	assert.equal(result.sdkUserMessageId, observed.inputs[0].uuid);
	assert.deepEqual(observed.terminals, []);
	assert.deepEqual(
		observed.events
			.filter(({ kind }) => kind === "assistant_delta")
			.map(({ payload }) => [payload.providerMessageId, payload.text]),
		[
			// The first result's answer had no stream, so its own text fills in.
			[`result-${observed.inputs[0].uuid}`, "first answer"],
			["message-2", "both answered"],
		],
	);
	await controller.close();
});

// hebbianai/dure#1075: a host prompt that reaches Claude while it runs a turn
// of its own, with a tool boundary still ahead, is folded into that turn, as
// the pinned CLI shows. That turn's one result names Claude's origin and no
// prompt, and no later result comes, so it answers the host turn.
test("a host prompt Claude folds into a turn of its own ends with that turn's result", { timeout: 5_000 }, async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		steeredQuery(observed, (output, inputs) => {
			const prompt = inputs.at(-1).uuid;
			if (inputs.length > 1) {
				output.push(successResult(prompt));
				return;
			}
			output.push(commandLifecycle(prompt, "queued"));
			output.push(commandLifecycle(prompt, "started"));
			pushOwnTurn(output, observed.bindings.at(-1), "answered inside Claude's turn");
			output.push(commandLifecycle(prompt, "completed"));
		}),
	);

	const result = await controller.startTurn({ clientMessageId: "folded-prompt-message-1", input: "go" });
	assert.equal(result.durationMs, 99, "Claude's own turn answered the prompt");
	assert.equal(result.sdkUserMessageId, observed.inputs[0].uuid);
	assert.deepEqual(
		observed.events
			.filter(({ kind }) => kind === "provider_turn_result")
			.map(({ payload }) => payload.durationMs),
		[99],
	);
	assert.ok(
		observed.events.some(
			({ kind, payload }) =>
				kind === "assistant_delta" && payload.text === "answered inside Claude's turn",
		),
	);

	const next = await controller.startTurn({ clientMessageId: "folded-prompt-message-2", input: "hello" });
	assert.equal(next.sdkUserMessageId, observed.inputs[1].uuid);
	assert.deepEqual(observed.terminals, []);
	assert.equal(observed.closeCalls, 0);
	await controller.close();
});

// hebbianai/dure#1135: what the driver publishes about each prompt Claude has
// not taken up. A short hold keeps these tests fast; a release waits 1 s.
const PROMPT_WAITING_AFTER_MS = 20;

function promptStates(observed) {
	return observed.events
		.filter(({ kind }) => kind === "provider_prompt_state")
		.map(({ payload }) => payload);
}

test("a prompt Claude holds behind a turn of its own reads as waiting until Claude takes it up", { timeout: 5_000 }, async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		steeredQuery(observed, (output, inputs) => {
			// Claude is inside a turn of its own, a background task's report,
			// with no tool boundary ahead: it queues the prompt, finishes its
			// own turn, then answers the prompt in a turn for it.
			const prompt = inputs[0].uuid;
			output.push(commandLifecycle(prompt, "queued"));
			setTimeout(() => {
				pushOwnTurn(output, observed.bindings.at(-1), "the task finished");
				output.push(commandLifecycle(prompt, "started"));
				pushAssistantMessage(output, { delta: "answered", providerMessageId: "message-1" });
				output.push(successResult(prompt, "answered"));
				output.push(commandLifecycle(prompt, "completed"));
			}, 10 * PROMPT_WAITING_AFTER_MS);
		}),
		{ promptWaitingAfterMs: PROMPT_WAITING_AFTER_MS },
	);

	const result = await controller.startTurn({ clientMessageId: "held-prompt-message-1", input: "go" });
	assert.equal(result.sdkUserMessageId, observed.inputs[0].uuid);
	assert.deepEqual(promptStates(observed), [
		{ clientMessageId: "held-prompt-message-1", state: "waiting" },
		{ clientMessageId: "held-prompt-message-1", state: "started" },
	]);
	const kinds = observed.events.map(({ kind }) => kind);
	assert.ok(
		kinds.indexOf("provider_prompt_state") < kinds.indexOf("assistant_delta"),
		"it reads as waiting while Claude still works on its own turn",
	);
	await controller.close();
});

test("a prompt Claude takes up at once publishes no state", { timeout: 5_000 }, async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		steeredQuery(observed, (output, inputs) => {
			const prompt = inputs.at(-1).uuid;
			output.push(commandLifecycle(prompt, "queued"));
			output.push(commandLifecycle(prompt, "started"));
			pushAssistantMessage(output, { delta: "answered", providerMessageId: `message-${inputs.length}` });
			output.push(successResult(prompt, "answered"));
			output.push(commandLifecycle(prompt, "completed"));
		}),
		{ promptWaitingAfterMs: PROMPT_WAITING_AFTER_MS },
	);

	await controller.startTurn({ clientMessageId: "prompt-taken-up-message-1", input: "go" });
	await new Promise((resolve) => setTimeout(resolve, 3 * PROMPT_WAITING_AFTER_MS));
	assert.deepEqual(promptStates(observed), []);
	await controller.close();
});

test("a steer Claude holds behind a tool call and then drops reads as waiting, then canceled", { timeout: 5_000 }, async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		steeredQuery(observed, (output, inputs) => {
			const [prompt, steer] = inputs.map(({ uuid }) => uuid);
			if (inputs.length === 1) {
				output.push(commandLifecycle(prompt, "queued"));
				output.push(commandLifecycle(prompt, "started"));
				pushAssistantMessage(output, { delta: "working", providerMessageId: "message-1", toolUse: true });
				return;
			}
			// The steer waits for the running tool call to return; Claude then
			// drops it and ends the turn.
			output.push(commandLifecycle(steer, "queued"));
			setTimeout(() => {
				output.push(commandLifecycle(steer, "cancelled"));
				output.push(successResult(prompt, "done"));
			}, 10 * PROMPT_WAITING_AFTER_MS);
		}),
		{ promptWaitingAfterMs: PROMPT_WAITING_AFTER_MS },
	);

	const turn = controller.startTurn({ clientMessageId: "dropped-steer-message-1", input: "work" });
	await waitForCondition(() => observed.inputs.length === 1);
	controller.steerTurn({ clientMessageId: "dropped-steer-message-2", input: "also this" });
	await turn;
	assert.deepEqual(promptStates(observed), [
		{ clientMessageId: "dropped-steer-message-2", state: "waiting" },
		{ clientMessageId: "dropped-steer-message-2", state: "canceled" },
	]);
	await controller.close();
});

test("a held prompt whose turn ended publishes nothing more", { timeout: 5_000 }, async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		steeredQuery(observed, (output, inputs) => {
			output.push(commandLifecycle(inputs[0].uuid, "queued"));
			output.fail(new Error("stream ended"));
		}),
		{ promptWaitingAfterMs: PROMPT_WAITING_AFTER_MS },
	);

	await assert.rejects(controller.startTurn({ clientMessageId: "ended-turn-message-1", input: "go" }));
	await new Promise((resolve) => setTimeout(resolve, 3 * PROMPT_WAITING_AFTER_MS));
	assert.deepEqual(promptStates(observed), []);
});

// The plain case of hebbianai/dure#1075, with no turn of Claude's own: a
// steer lands in a running turn, then two inputs queued behind it start one
// after the other, each as soon as the turn ahead of it has ended. The steer
// is folded in at a tool boundary, or, with none left, answered in a turn of
// its own after the turn's result, as the pinned CLI shows.
for (const [steerTiming, steeredDurationMs] of [["folded in", 11], ["answered on its own", 22]]) {
	test(`inputs queued behind a plain turn with a steer ${steerTiming} each start once the turn ahead ends`, { timeout: 5_000 }, async () => {
		const prepared = binding();
		const observed = observations(prepared);
		const controller = await createController(
			prepared,
			observed,
			steeredQuery(observed, (output, inputs) => {
				const [prompt, steer] = inputs.map(({ uuid }) => uuid);
				const latest = inputs.at(-1).uuid;
				if (inputs.length === 1) {
					output.push(commandLifecycle(prompt, "queued"));
					output.push(commandLifecycle(prompt, "started"));
					pushAssistantMessage(output, { delta: "working", providerMessageId: "message-1", toolUse: true });
					return;
				}
				if (inputs.length === 2 && steerTiming === "folded in") {
					output.push(commandLifecycle(steer, "queued"));
					output.push(commandLifecycle(steer, "started"));
					pushAssistantMessage(output, { delta: "answered with the steer", providerMessageId: "message-2" });
					output.push(successResult(prompt, "answered with the steer"));
					return;
				}
				if (inputs.length === 2) {
					output.push(commandLifecycle(steer, "queued"));
					pushAssistantMessage(output, { delta: "first answer", providerMessageId: "message-2" });
					output.push(successResult(prompt, "first answer"));
					output.push(commandLifecycle(steer, "started"));
					pushAssistantMessage(output, { delta: "steered answer", providerMessageId: "message-3" });
					output.push({ ...successResult(steer, "steered answer"), duration_ms: 22 });
					return;
				}
				output.push(commandLifecycle(latest, "queued"));
				output.push(commandLifecycle(latest, "started"));
				pushAssistantMessage(output, { delta: `queued answer ${inputs.length}`, providerMessageId: `message-${inputs.length + 2}` });
				output.push({ ...successResult(latest, `queued answer ${inputs.length}`), duration_ms: 30 + inputs.length });
			}),
		);

		const running = controller.startTurn({ clientMessageId: `plain-${steeredDurationMs}-message-1`, input: "work" });
		await waitForCondition(() => observed.inputs.length === 1);
		controller.steerTurn({ clientMessageId: `plain-${steeredDurationMs}-message-2`, input: "also this" });
		const steered = await running;
		assert.equal(steered.durationMs, steeredDurationMs);
		assert.equal(steered.sdkUserMessageId, observed.inputs[0].uuid);
		// What the conversation queue does at each turn's end: start the next.
		for (const [index, durationMs] of [[3, 33], [4, 34]]) {
			const queued = await controller.startTurn({ clientMessageId: `plain-${steeredDurationMs}-message-${index}`, input: `queued ${index}` });
			assert.equal(queued.durationMs, durationMs);
			assert.equal(queued.sdkUserMessageId, observed.inputs[index - 1].uuid);
		}
		assert.deepEqual(
			observed.events
				.filter(({ kind }) => kind === "provider_turn_result")
				.map(({ payload }) => payload.durationMs),
			[steeredDurationMs, 33, 34],
		);
		assert.deepEqual(observed.terminals, []);
		assert.equal(observed.closeCalls, 0);
		await controller.close();
	});
}

// hebbianai/dure#1992: Claude runs turns of its own beside the host's. What
// they stream is not the host turn's, so none of it ends the session: their
// results and the results of their tool calls stay provider evidence, and a
// host turn open beside them waits for its own answer. Each order below is
// the one the pinned CLI streams.
function answerPrompt(output, prompt, text, providerMessageId, durationMs = 11) {
	output.push(commandLifecycle(prompt, "queued"));
	output.push(commandLifecycle(prompt, "started"));
	pushAssistantMessage(output, { delta: text, providerMessageId });
	output.push({ ...successResult(prompt, text), duration_ms: durationMs });
	output.push(commandLifecycle(prompt, "completed"));
}

function turnResults(observed) {
	return observed.events
		.filter(({ kind }) => kind === "provider_turn_result")
		.map(({ payload }) => [payload.sdkUserMessageId, payload.durationMs]);
}

async function ownTurnOpened(observed, providerMessageId) {
	await waitForCondition(
		() =>
			observed.terminals.length > 0 ||
			observed.events.some(
				({ kind, payload }) =>
					kind === "assistant_message_completed" &&
					payload.providerMessageId === providerMessageId,
			),
	);
}

// hebbianai/dure#2790: the turn Claude runs on its own when a background
// task reports back is refused at the account's limit as the pinned CLI
// streams it (Claude Code 2.1.351 against a stand-in API): a rejected
// reading, the synthetic message, then a result that says it failed.
const WEEKLY_LIMIT = "You've hit your weekly limit · resets 11:37am (UTC)";
const OWN_RESULT_UUID = "eeeeeeee-0000-4111-8222-333333333333";

function rejectedReading(resetsAt) {
	return {
		rate_limit_info: { isUsingOverage: false, rateLimitType: "seven_day", resetsAt, status: "rejected" },
		session_id: SESSION_ID,
		type: "rate_limit_event",
		uuid: "bbbbbbbb-0000-4111-8222-333333333333",
	};
}

function limitedOwnTurnResult(ownTurn) {
	return {
		...ownTurnResultMessage(ownTurn, WEEKLY_LIMIT),
		api_error_status: 429,
		is_error: true,
		terminal_reason: "api_error",
		uuid: OWN_RESULT_UUID,
	};
}

for (const ownTurn of OWN_TURNS) {
	test(`${ownTurn.name} between host turns runs as a turn of Claude's own`, { timeout: 5_000 }, async () => {
		const prepared = binding();
		const observed = observations(prepared);
		const controller = await createController(
			prepared,
			observed,
			steeredQuery(observed, (output, inputs) => {
				const prompt = inputs.at(-1).uuid;
				answerPrompt(output, prompt, `answer ${inputs.length}`, `message-${inputs.length}`);
				if (inputs.length > 1) return;
				pushOwnTurn(output, observed.bindings.at(-1), "Claude's own answer", {
					ownTurn,
				});
			}),
		);

		await controller.startTurn({ clientMessageId: "own-between-message-1", input: "go" });
		await waitForCondition(
			() => observed.terminals.length > 0 || observed.ownTurns[0]?.outcome !== undefined,
		);
		assert.deepEqual(observed.terminals, [], "Claude's own result is not a stream failure");
		assert.deepEqual(observed.children[0].hostFailures, []);
		assert.equal(observed.ownTurns[0].outcome.result?.durationMs, 99);
		assert.ok(
			observed.events.some(
				({ kind, payload }) => kind === "assistant_delta" && payload.text === "Claude's own answer",
			),
			"what Claude said in its own turn reaches the timeline",
		);

		const next = await controller.startTurn({ clientMessageId: "own-between-message-2", input: "hello" });
		assert.equal(next.sdkUserMessageId, observed.inputs[1].uuid);
		assert.deepEqual(
			turnResults(observed),
			[
				[observed.inputs[0].uuid, 11],
				[null, 99],
				[observed.inputs[1].uuid, 11],
			],
			"Claude's own turn has its result between the host's",
		);
		assert.equal(observed.ownTurns.length, 1);
		assert.deepEqual(observed.terminals, []);
		await controller.close();
	});

	test(`a prompt and a steer sent while ${ownTurn.name} has a tool call open are answered`, { timeout: 5_000 }, async () => {
		const prepared = binding();
		const observed = observations(prepared);
		const controller = await createController(
			prepared,
			observed,
			steeredQuery(observed, (output, inputs) => {
				const latest = inputs.at(-1).uuid;
				if (inputs.length === 1) {
					answerPrompt(output, latest, "first answer", "message-1");
					// Then Claude's own turn calls a tool, with no host turn open.
					pushOwnTurnOpening(output, observed.bindings.at(-1), { ownTurn });
					pushAssistantMessage(output, {
						delta: "checking on its own",
						providerMessageId: "message-own",
						toolUse: true,
					});
					return;
				}
				if (inputs.length > 3) {
					answerPrompt(output, latest, "next answer", "message-next");
					return;
				}
				// The prompt, then a steer, reach Claude while that call runs.
				output.push(commandLifecycle(latest, "queued"));
				if (inputs.length === 2) return;
				// The call returns, and Claude takes both up at that boundary and
				// answers them inside its own turn, whose result names the last.
				const [, prompt, steer] = inputs.map(({ uuid }) => uuid);
				output.push(toolResultMessage("tool-use-1"));
				output.push(commandLifecycle(prompt, "started"));
				output.push(commandLifecycle(steer, "started"));
				pushAssistantMessage(output, { delta: "answered both", providerMessageId: "message-2" });
				output.push(ownTurnResultMessage(ownTurn, "answered both", steer));
			}),
		);

		await controller.startTurn({ clientMessageId: "own-tool-message-1", input: "go" });
		await ownTurnOpened(observed, "message-own");
		// The backend had not recorded Claude's turn yet, so it started one for
		// the prompt; the running turn goes on as the prompt's.
		const turn = controller.startTurn({ clientMessageId: "own-tool-message-2", input: "a prompt" });
		await waitForCondition(() => observed.inputs.length === 2);
		controller.steerTurn({ clientMessageId: "own-tool-message-3", input: "and a steer" });
		const result = await turn;
		assert.equal(result.durationMs, 99, "Claude's own turn answered the prompt and the steer");
		assert.equal(result.sdkUserMessageId, observed.inputs[1].uuid);
		assert.deepEqual(observed.terminals, [], "the call's result is not a stream failure");
		assert.equal(observed.ownTurns.length, 1);
		assert.deepEqual(
			observed.ownTurns[0].outcome,
			{ result },
			"the prompt's turn is the one Claude began",
		);
		assert.deepEqual(
			observed.events
				.filter(({ kind }) => kind === "tool_started" || kind === "tool_result")
				.map(({ kind, payload }) => [kind, payload.toolCallId]),
			[
				["tool_started", "tool-use-1"],
				["tool_result", "tool-use-1"],
			],
			"the call belongs to the turn that runs it",
		);

		const next = await controller.startTurn({ clientMessageId: "own-tool-message-4", input: "hello" });
		assert.equal(next.sdkUserMessageId, observed.inputs[3].uuid);
		assert.deepEqual(observed.terminals, []);
		assert.equal(observed.closeCalls, 0);
		await controller.close();
	});

	test(`a message the person sends while ${ownTurn.name} runs steers that turn`, { timeout: 5_000 }, async () => {
		const prepared = binding();
		const observed = observations(prepared);
		const controller = await createController(
			prepared,
			observed,
			steeredQuery(observed, (output, inputs) => {
				const latest = inputs.at(-1).uuid;
				if (inputs.length === 1) {
					answerPrompt(output, latest, "first answer", "message-1");
					pushOwnTurnOpening(output, observed.bindings.at(-1), { ownTurn });
					pushAssistantMessage(output, {
						delta: "checking on its own",
						providerMessageId: "message-own",
						toolUse: true,
					});
					return;
				}
				if (inputs.length > 2) {
					answerPrompt(output, latest, "next answer", "message-next");
					return;
				}
				// Claude takes the steer up at the call's boundary and answers it
				// in its own turn, whose result names it.
				output.push(commandLifecycle(latest, "queued"));
				output.push(toolResultMessage("tool-use-1"));
				output.push(commandLifecycle(latest, "started"));
				pushAssistantMessage(output, { delta: "answered the steer", providerMessageId: "message-2" });
				output.push(ownTurnResultMessage(ownTurn, "answered the steer", latest));
			}),
		);

		await controller.startTurn({ clientMessageId: "own-steer-message-1", input: "go" });
		await ownTurnOpened(observed, "message-own");
		controller.steerTurn({ clientMessageId: "own-steer-message-2", input: "a steer" });
		await waitForCondition(
			() => observed.terminals.length > 0 || observed.ownTurns[0]?.outcome !== undefined,
		);
		assert.deepEqual(observed.terminals, []);
		assert.equal(observed.inputs.length, 2, "the steer rode into the running turn");
		const { result } = observed.ownTurns[0].outcome;
		assert.equal(result?.durationMs, 99, "the steer's answer ends Claude's turn");
		assert.equal(result.isError, false);
		assert.ok(
			observed.events.some(
				({ kind, payload }) => kind === "assistant_delta" && payload.text === "answered the steer",
			),
		);
		const next = await controller.startTurn({ clientMessageId: "own-steer-message-3", input: "hello" });
		assert.equal(next.sdkUserMessageId, observed.inputs[2].uuid);
		await controller.close();
	});

	test(`a prompt Claude holds behind ${ownTurn.name} ends with its own answer`, { timeout: 5_000 }, async () => {
		const prepared = binding();
		const observed = observations(prepared);
		const controller = await createController(
			prepared,
			observed,
			steeredQuery(observed, (output, inputs) => {
				const latest = inputs.at(-1).uuid;
				if (inputs.length === 1) {
					answerPrompt(output, latest, "first answer", "message-1");
					// Then Claude's own turn streams its last reply.
					pushOwnTurnOpening(output, observed.bindings.at(-1), { ownTurn });
					pushAssistantMessage(output, { delta: "Claude's own answer", providerMessageId: "message-own" });
					return;
				}
				// The prompt arrives with no tool boundary left: Claude ends its
				// own turn first, then answers the prompt in a turn for it.
				output.push(commandLifecycle(latest, "queued"));
				output.push(ownTurnResultMessage(ownTurn, "Claude's own answer"));
				output.push(commandLifecycle(latest, "started"));
				output.push(initializationMessage(observed.bindings.at(-1)));
				pushAssistantMessage(output, { delta: "the prompt's answer", providerMessageId: "message-2" });
				output.push({ ...successResult(latest, "the prompt's answer"), duration_ms: 22 });
				output.push(commandLifecycle(latest, "completed"));
			}),
		);

		await controller.startTurn({ clientMessageId: "own-held-message-1", input: "go" });
		await ownTurnOpened(observed, "message-own");
		const result = await controller.startTurn({ clientMessageId: "own-held-message-2", input: "hello" });
		assert.equal(result.durationMs, 22, "the prompt's own result ends its turn, not Claude's");
		assert.deepEqual(observed.terminals, []);
		assert.deepEqual(turnResults(observed), [
			[observed.inputs[0].uuid, 11],
			[observed.inputs[1].uuid, 22],
		]);
		assert.deepEqual(
			observed.events
				.filter(({ kind }) => kind === "assistant_delta")
				.map(({ payload }) => payload.text),
			["first answer", "Claude's own answer", "the prompt's answer"],
		);
		await controller.close();
	});

	test(`${ownTurn.name} that its limit refuses fails as a turn of Claude's own`, { timeout: 5_000 }, async () => {
		const soon = Math.floor(Date.now() / 1000) + 3600;
		const prepared = binding();
		const observed = observations(prepared);
		const controller = await createController(
			prepared,
			observed,
			steeredQuery(observed, (output, inputs) => {
				answerPrompt(output, inputs.at(-1).uuid, `answer ${inputs.length}`, `message-${inputs.length}`);
				if (inputs.length > 1) return;
				pushOwnTurnOpening(output, observed.bindings.at(-1), { ownTurn });
				output.push(rejectedReading(soon));
				output.push(apiErrorMessage("rate_limit", WEEKLY_LIMIT));
				output.push(limitedOwnTurnResult(ownTurn));
			}),
			{ usageLimitErrorPrefixes: SDK_USAGE_LIMIT_PREFIXES },
		);

		await controller.startTurn({ clientMessageId: "own-limit-message-1", input: "go" });
		await waitForCondition(
			() => observed.terminals.length > 0 || observed.ownTurns[0]?.outcome !== undefined,
		);
		assert.deepEqual(observed.terminals, [], "Claude's own stop is not a stream failure");
		const { error } = observed.ownTurns[0].outcome;
		assert.equal(error?.message, "dure_claude_agent_sdk_turn_failed");
		// Claude labels the refusal `rate_limit`; the rejected reading says
		// a usage window refused it.
		assert.equal(error.reason, "usage_limit");
		assert.equal(error.resetsAtMs, soon * 1000);
		assert.deepEqual(error.providerCause, {
			error: "rate_limit",
			message: WEEKLY_LIMIT,
			requiredRuntimeVersion: null,
			status: 429,
		});
		// The next prompt starts a turn of the host's, which Claude answers.
		const next = await controller.startTurn({ clientMessageId: "own-limit-message-2", input: "hello" });
		assert.equal(next.sdkUserMessageId, observed.inputs[1].uuid);
		assert.equal(observed.ownTurns.length, 1);
		await controller.close();
	});

	test(`a prompt Claude holds behind ${ownTurn.name} that its limit refuses reports the stop as its own`, { timeout: 5_000 }, async () => {
		const soon = Math.floor(Date.now() / 1000) + 3600;
		const prepared = binding();
		const observed = observations(prepared);
		const controller = await createController(
			prepared,
			observed,
			steeredQuery(observed, (output, inputs) => {
				const latest = inputs.at(-1).uuid;
				if (inputs.length === 1) {
					answerPrompt(output, latest, "first answer", "message-1");
					pushOwnTurnOpening(output, observed.bindings.at(-1), { ownTurn });
					output.push(rejectedReading(soon));
					output.push(apiErrorMessage("rate_limit", WEEKLY_LIMIT));
					return;
				}
				// Claude ends its own turn at the limit, then the prompt's turn
				// meets the same limit.
				output.push(commandLifecycle(latest, "queued"));
				output.push(limitedOwnTurnResult(ownTurn));
				output.push(commandLifecycle(latest, "started"));
				output.push(initializationMessage(observed.bindings.at(-1)));
				output.push(rejectedReading(soon));
				output.push(apiErrorMessage("rate_limit", WEEKLY_LIMIT));
				output.push({
					...successResult(latest, WEEKLY_LIMIT),
					api_error_status: 429,
					is_error: true,
					terminal_reason: "api_error",
				});
			}),
			{ usageLimitErrorPrefixes: SDK_USAGE_LIMIT_PREFIXES },
		);

		await controller.startTurn({ clientMessageId: "own-held-limit-message-1", input: "go" });
		await ownTurnOpened(observed, "message-api-error");
		await assert.rejects(
			controller.startTurn({ clientMessageId: "own-held-limit-message-2", input: "hello" }),
			(error) => error.reason === "usage_limit" && error.resetsAtMs === soon * 1000,
		);
		assert.deepEqual(
			observed.events.filter(({ kind }) => kind === "provider_turn_failed"),
			[],
			"the open host turn reports where the conversation stopped",
		);
		await controller.close();
	});
}

test("a result naming a prompt the turn never sent still fails the stream", async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		steeredQuery(observed, (output, inputs) => {
			// Claude took the turn's prompt up, then names another in its result.
			output.push(commandLifecycle(inputs[0].uuid, "queued"));
			output.push(commandLifecycle(inputs[0].uuid, "started"));
			output.push(successResult("12345678-1234-4234-8234-0000000000ff"));
		}),
	);

	await assert.rejects(
		controller.startTurn({ clientMessageId: "unknown-prompt-message-1", input: "hello" }),
		/dure_claude_agent_sdk_stream_failed/u,
	);
	const reason = "sdk_stream_failed:result_message_identity_mismatch";
	assert.deepEqual(observed.terminals, [{ reason }]);
	assert.deepEqual(observed.children[0].hostFailures, [reason]);
});

test("a stream failure between turns names its adapter error to the timeline and the relay", async () => {
	const prepared = binding();
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		steeredQuery(observed, (output, inputs) => {
			output.push(successResult(inputs[0].uuid));
			// A message the driver cannot follow: it fails closed and ends
			// the session (#1081).
			output.push({
				message: { content: "not a list of blocks", id: "message-invalid", role: "assistant" },
				parent_tool_use_id: null,
				session_id: SESSION_ID,
				type: "assistant",
				uuid: "ffffffff-0000-4111-8222-444444444444",
			});
		}),
	);

	await controller.startTurn({ clientMessageId: "invalid-message-1", input: "hello" });
	await waitForCondition(() => observed.terminals.length === 1);
	const reason = "sdk_stream_failed:assistant_content_invalid";
	assert.deepEqual(observed.terminals, [{ reason }]);
	assert.deepEqual(observed.children[0].hostFailures, [reason]);
	assert.equal(observed.closeCalls, 1);
});

const SDK_USAGE_LIMIT_PREFIXES = Object.freeze(["You've hit your", "Fable 5 requires usage credits"]);

test("a usage-limit result classifies as a bounded reason, not from the event text", async () => {
	const prepared = binding(3, null);
	const observed = observations(prepared);
	const limitText = "You've hit your limit · resets 3pm (America/Los_Angeles)";
	const controller = await createController(
		prepared,
		observed,
		scriptedQuery(observed, {
			assistantMessages: false,
			resultPatch: { is_error: true, result: limitText },
		}),
		{ usageLimitErrorPrefixes: SDK_USAGE_LIMIT_PREFIXES },
	);
	await assert.rejects(
		controller.startTurn({ clientMessageId: "limit-turn-1", input: "go" }),
		(error) =>
			/dure_claude_agent_sdk_turn_failed/u.test(error.message) &&
			error.reason === "usage_limit",
	);
	const result = observed.events.find(({ kind }) => kind === "provider_turn_result");
	assert.equal(result.payload.isError, true);
	assert.equal(result.payload.failureReason, "usage_limit");
	assert.equal(JSON.stringify(observed.events).includes("resets 3pm"), false);
	await controller.close();
});

test("a usage-limit failure carries the reset its provider reported, and only that number", async () => {
	const rateLimit = (rate_limit_info) => ({
		rate_limit_info,
		session_id: SESSION_ID,
		type: "rate_limit_event",
		uuid: "bbbbbbbb-0000-4111-8222-333333333333",
	});
	const soon = Math.floor(Date.now() / 1000) + 3600;
	for (const [beforeResult, result, expected] of [
		[[rateLimit({ resetsAt: soon, status: "rejected" })], "You've hit your limit", soon * 1000],
		// A later allowed reading means the rejection no longer applies.
		[
			[
				rateLimit({ resetsAt: soon, status: "rejected" }),
				rateLimit({ resetsAt: soon, status: "allowed" }),
			],
			"You've hit your limit",
			undefined,
		],
		[[], `Claude AI usage limit reached|${soon}`, soon * 1000],
		[[], "You've hit your limit · resets 3pm", undefined],
		[[rateLimit({ resetsAt: soon + 30 * 86_400, status: "rejected" })], "You've hit your limit", undefined],
	]) {
		const prepared = binding(3, null);
		const observed = observations(prepared);
		const controller = await createController(
			prepared,
			observed,
			scriptedQuery(observed, {
				assistantMessages: false,
				beforeResult,
				resultPatch: { is_error: true, result },
			}),
			{ usageLimitErrorPrefixes: SDK_USAGE_LIMIT_PREFIXES },
		);
		await assert.rejects(
			controller.startTurn({ clientMessageId: "limit-reset-turn-1", input: "go" }),
			(error) => error.reason === "usage_limit" && error.resetsAtMs === expected,
		);
		await controller.close();
	}
});

// The synthetic message the pinned CLI emits for a failed API request (as
// recorded from Claude Code 2.1.234 against a stand-in API, #1230).
function apiErrorMessage(error, text) {
	return {
		error,
		message: {
			content: [{ text, type: "text" }],
			id: "message-api-error",
			model: "<synthetic>",
			role: "assistant",
			type: "message",
		},
		parent_tool_use_id: null,
		session_id: SESSION_ID,
		type: "assistant",
		uuid: "dddddddd-0000-4111-8222-333333333333",
	};
}

test("a failed turn carries Claude's own class, HTTP status and words as its cause", async () => {
	const tooNew =
		"API Error: 400 Claude Code 2.1.234 does not support this model; version 2.1.290 or newer is required.";
	for (const [error, text, status, reason, requiredRuntimeVersion = null] of [
		// The provider names the Claude Code version the model needs.
		["unknown", tooNew, 400, "provider_error", "2.1.290"],
		["unknown", "API Error: 400 messages: text content blocks must be non-empty", 400, "provider_error"],
		["model_not_found", "There's an issue with the selected model (claude-qa).", 404, "provider_error"],
		["server_error", "API Error: Connection dropped (ECONNRESET)", null, "provider_error"],
		["authentication_failed", "Failed to authenticate. API Error: 401 OAuth token has expired.", 401, "authentication_failed"],
	]) {
		const prepared = binding(3, null);
		const observed = observations(prepared);
		const controller = await createController(
			prepared,
			observed,
			scriptedQuery(observed, {
				assistantMessages: false,
				beforeResult: [apiErrorMessage(error, text)],
				resultPatch: { api_error_status: status, is_error: true, result: text },
			}),
		);
		await assert.rejects(
			controller.startTurn({ clientMessageId: "caused-turn-1", input: "go" }),
			(failure) => {
				assert.equal(failure.reason, reason);
				assert.deepEqual(failure.providerCause, {
					error,
					message: text,
					requiredRuntimeVersion,
					status,
				});
				return true;
			},
		);
		// The message that reported it adds no row of its own.
		assert.deepEqual(
			observed.events.find(({ kind }) => kind === "assistant_message_completed").payload,
			{
				blockCount: 1,
				parentToolUseId: null,
				providerMessageId: "message-api-error",
				providerSessionId: SESSION_ID,
			},
		);
		await controller.close();
	}
});

test("a failure's words keep no credential they quote", async () => {
	const prepared = binding(3, null);
	const observed = observations(prepared);
	const controller = await createController(
		prepared,
		observed,
		scriptedQuery(observed, {
			assistantMessages: false,
			resultPatch: {
				is_error: true,
				result:
					"API Error: Connection error via https://ops:hunter2@proxy.example:8080 " +
					"with sk-ant-api03-abcDEF_123 and Authorization: Bearer eyJhbGciOi.payload " +
					"at /v1/messages?api_key=k-123&beta=true",
			},
		}),
	);
	await assert.rejects(
		controller.startTurn({ clientMessageId: "redacted-turn-1", input: "go" }),
		(failure) => {
			assert.equal(
				failure.providerCause.message,
				"API Error: Connection error via https://***@proxy.example:8080 " +
					"with sk-ant-*** and Authorization: Bearer *** " +
					"at /v1/messages?api_key=***&beta=true",
			);
			return true;
		},
	);
	await controller.close();
});

// Claude Code 2.1.351 labels a turn its weekly limit refuses `rate_limit`,
// beside a rejected reading of that usage window (#2790). The reading only
// says which limit refused a turn that failed on one.
test("a limit refusal with a rejected reading is a usage limit, and the reading reclassifies nothing else", async () => {
	const soon = Math.floor(Date.now() / 1000) + 3600;
	const throttled = "API Error: 429 Too many requests";
	const overloaded = "API Error: 529 Overloaded.";
	const onOverage = { ...rejectedReading(soon) };
	onOverage.rate_limit_info = { ...onOverage.rate_limit_info, isUsingOverage: true };
	const refused = (status, words) => ({ api_error_status: status, is_error: true, result: words });
	for (const [name, beforeResult, resultPatch, expected] of [
		["refused beside the reading", [rejectedReading(soon), apiErrorMessage("rate_limit", WEEKLY_LIMIT)], refused(429, WEEKLY_LIMIT), "usage_limit"],
		["a bare 429 beside the reading", [rejectedReading(soon)], refused(429, ""), "usage_limit"],
		["refused with no reading", [apiErrorMessage("rate_limit", throttled)], refused(429, throttled), "rate_limit"],
		["refused while extra usage carries the account", [onOverage, apiErrorMessage("rate_limit", throttled)], refused(429, throttled), "rate_limit"],
		["overloaded after the reading", [rejectedReading(soon), apiErrorMessage("server_error", overloaded)], refused(529, overloaded), "provider_error"],
		[
			"a full context after the reading",
			[rejectedReading(soon)],
			{ is_error: true, result: "Prompt is too long", terminal_reason: "prompt_too_long" },
			"context_window_exceeded",
		],
	]) {
		const prepared = binding(3, null);
		const observed = observations(prepared);
		const controller = await createController(
			prepared,
			observed,
			scriptedQuery(observed, { assistantMessages: false, beforeResult, resultPatch }),
			{ usageLimitErrorPrefixes: SDK_USAGE_LIMIT_PREFIXES },
		);
		await assert.rejects(
			controller.startTurn({ clientMessageId: "refused-turn-1", input: "go" }),
			(error) => {
				assert.equal(error.reason, expected, name);
				return true;
			},
		);
		assert.equal(
			observed.events.find(({ kind }) => kind === "provider_turn_result").payload
				.failureReason,
			expected,
			name,
		);
		await controller.close();
	}
});

/** The members of a string union the pinned SDK declares in its types. */
function pinnedSdkUnion(name) {
	const entry = createRequire(import.meta.url).resolve("@anthropic-ai/claude-agent-sdk");
	const types = fs.readFileSync(path.join(path.dirname(entry), "sdk.d.ts"), "utf8");
	const declared = types.match(new RegExp(`export declare type ${name} = ([^;]+);`, "u"));
	assert.ok(declared, `the pinned SDK declares ${name}`);
	return declared[1].split("|").map((member) => member.trim().replace(/^'|'$/gu, ""));
}

// Every typed signal the pinned SDK gives a failed turn (its
// `SDKAssistantMessageError` and `TerminalReason`, read from its types, so a
// new member fails here until it has a row) and each HTTP status that says
// the account's limit or login stopped it classifies so, and a move to
// another account goes at once (#3246). A budget the person set on the
// session is theirs, not the account's: `five_hour_line_reached` is the share
// of the 5-hour limit they allowed this session (Claude Code 2.1.353), and
// `budget_exhausted` its spend budget. Another account would stop there too.
test("every Claude signal of the account's limit or login classifies so, and the session's own budgets do not", async () => {
	const assistantErrors = {
		authentication_failed: "authentication_failed",
		oauth_org_not_allowed: "authentication_failed",
		account_on_hold: "provider_error",
		verification_required: "provider_error",
		billing_error: "usage_limit",
		// With no rejected reading of a usage window.
		rate_limit: "rate_limit",
		overloaded: "provider_error",
		invalid_request: "provider_error",
		model_not_found: "provider_error",
		server_error: "provider_error",
		unknown: "provider_error",
		max_output_tokens: "provider_error",
		cloud_credential_error: "provider_error",
	};
	const terminalReasons = {
		blocking_limit: "usage_limit",
		prompt_too_long: "context_window_exceeded",
		five_hour_line_reached: "provider_error",
		budget_exhausted: "provider_error",
		rapid_refill_breaker: "provider_error",
		image_error: "provider_error",
		model_error: "provider_error",
		api_error: "provider_error",
		malformed_tool_use_exhausted: "provider_error",
		aborted_streaming: "provider_error",
		aborted_tools: "provider_error",
		stop_hook_prevented: "provider_error",
		hook_stopped: "provider_error",
		tool_deferred: "provider_error",
		max_turns: "provider_error",
		background_requested: "provider_error",
		// Claude ended the conversation itself, which no account changes.
		conversation_ended: "provider_error",
		completed: "provider_error",
		structured_output_retry_exhausted: "provider_error",
		tool_deferred_unavailable: "provider_error",
		turn_setup_failed: "provider_error",
	};
	assert.deepEqual(
		Object.keys(assistantErrors).sort(),
		pinnedSdkUnion("SDKAssistantMessageError").sort(),
		"a row for every error class the pinned SDK declares",
	);
	assert.deepEqual(
		Object.keys(terminalReasons).sort(),
		pinnedSdkUnion("TerminalReason").sort(),
		"a row for every terminal reason the pinned SDK declares",
	);
	const words = "API Error";
	const failed = (patch) => ({ is_error: true, result: words, ...patch });
	const cases = [
		...Object.entries(assistantErrors).map(([error, expected]) => [
			error,
			[apiErrorMessage(error, words)],
			failed({}),
			expected,
		]),
		...Object.entries(terminalReasons).map(([reason, expected]) => [
			reason,
			[],
			failed({ terminal_reason: reason }),
			expected,
		]),
		["HTTP 402", [], failed({ api_error_status: 402 }), "usage_limit"],
		["HTTP 401", [], failed({ api_error_status: 401 }), "authentication_failed"],
		// A 403 can be a policy, plan or region refusal that signing in again
		// cannot fix: one rule with `AgentTurnFailureReasonV1::from_http_status`.
		["HTTP 403", [], failed({ api_error_status: 403 }), "provider_error"],
		["HTTP 529", [], failed({ api_error_status: 529 }), "provider_error"],
	];
	for (const [name, beforeResult, resultPatch, expected] of cases) {
		const prepared = binding(3, null);
		const observed = observations(prepared);
		const controller = await createController(
			prepared,
			observed,
			scriptedQuery(observed, { assistantMessages: false, beforeResult, resultPatch }),
			{ usageLimitErrorPrefixes: SDK_USAGE_LIMIT_PREFIXES },
		);
		await assert.rejects(
			controller.startTurn({ clientMessageId: "limit-signal-turn-1", input: "go" }),
			(error) => {
				assert.equal(error.reason, expected, name);
				return true;
			},
		);
		assert.equal(
			observed.events.find(({ kind }) => kind === "provider_turn_result").payload
				.failureReason,
			expected,
			name,
		);
		await controller.close();
	}
});

test("an API auth status classifies as authentication_failed and other errors stay provider_error", async () => {
	for (const [resultPatch, expected] of [
		// Injected from the pinned SDK, not hand-copied: a new prefix classifies
		// the moment the SDK ships it.
		[{ is_error: true, result: "Fable 5 requires usage credits · buy more" }, "usage_limit"],
		[{ is_error: true, result: "Claude AI usage limit reached|1756800000" }, "usage_limit"],
		[{ is_error: true, result: "", api_error_status: 401 }, "authentication_failed"],
		[{ is_error: true, result: "", api_error_status: 429 }, "rate_limit"],
		[{ is_error: true, result: "something else went wrong" }, "provider_error"],
	]) {
		const prepared = binding(3, null);
		const observed = observations(prepared);
		const controller = await createController(
			prepared,
			observed,
			scriptedQuery(observed, { assistantMessages: false, resultPatch }),
			{ usageLimitErrorPrefixes: SDK_USAGE_LIMIT_PREFIXES },
		);
		await assert.rejects(
			controller.startTurn({ clientMessageId: "classified-turn-1", input: "go" }),
			(error) => error.reason === expected,
		);
		assert.equal(
			observed.events.find(({ kind }) => kind === "provider_turn_result").payload
				.failureReason,
			expected,
		);
		await controller.close();
	}
});
