import { createHash, randomUUID } from "node:crypto";

import { createClaudeQueryInteractionBroker } from "./agent-sdk-interactions.mjs";
import {
	claudeSummaryText,
	compactCommand,
	compactionTrigger,
	conversationSummary,
	fittedSummary,
} from "./claude-compaction.mjs";
import { errorReason } from "./error-reason.mjs";
import {
	attestClaudeRuntimeArtifact,
	claudeRuntimeArtifactDescriptor,
} from "./claude-runtime-artifact.mjs";
import { isEndpoint } from "./program-launch.mjs";
import { createClaudeRelaySpawner } from "./relay-spawned-process.mjs";
import { fitsSharedClaudeSdkHostEvent } from "./shared-sdk-host.mjs";
import { createTurnPrompts, PROMPT_WAITING_AFTER_MS } from "./turn-prompts.mjs";

const DEFAULT_INITIALIZATION_TIMEOUT_MS = 30_000;
const DEFAULT_CLOSE_TIMEOUT_MS = 5_000;
const MAX_TIMEOUT_MS = 120_000;
const DELTA_FRAGMENT_MAX_BYTES = 16 * 1024;
const MAX_LAUNCH_ARGUMENTS = 256;
const MAX_LAUNCH_ARGUMENT_BYTES = 32 * 1024;
const MAX_LAUNCH_ARGUMENT_TOTAL_BYTES = 256 * 1024;
const MAX_METADATA_STRING_BYTES = 4 * 1024;
const MAX_ACTIVE_TOOL_CALLS = 256;
// The shared host's bound on one Query's live background tasks.
const MAX_BACKGROUND_TASKS = 1_024;
// How long a background task's report that reaches Claude at rest counts as
// work before Claude begins its turn on it, which takes milliseconds.
const DEFAULT_REPORTED_TASK_GRACE_MS = 2_000;
// How long a running session has to take a pick of its model or effort,
// which takes milliseconds. One that never answers must not hold the change
// of its Agent.
const DEFAULT_TURN_SETTINGS_TIMEOUT_MS = 10_000;
const MAX_CANONICAL_STREAM_TEXT_BYTES = 256 * 1024;
const MAX_STREAM_DELTA_BYTES = 2 * 1024 * 1024;
const MAX_TRACE_CONTEXT_BYTES = 4 * 1024;
const SDK_ENTRYPOINT = "sdk-ts";
// What the pinned SDK adds to the Claude process environment on its own:
// trace context (any bounded value) and its fixed runtime flags (exact value).
const SDK_ADDED_ENVIRONMENT = new Map([
	["TRACEPARENT", null],
	["TRACESTATE", null],
	["BUN_ENABLE_CRASH_REPORTING", "0"],
	["CLAUDE_CODE_SDK_READS_SESSION_STATE", "1"],
	["CLAUDE_CODE_SDK_READS_STARTUP_MARKS", "1"],
]);
const SAFE_OPERATION_TOKEN = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/u;
const MAX_PROVIDER_COMMANDS = 96;
const MAX_COMMAND_ALIASES = 4;
const MAX_COMMAND_DESCRIPTION_CHARS = 240;
const MAX_COMMAND_ARGUMENT_HINT_CHARS = 80;
const SAFE_COMMAND_NAME = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,63}$/u;

function clippedText(value, maxChars) {
	if (typeof value !== "string") return null;
	const text = value.replace(/\s+/gu, " ").trim();
	if (!text) return null;
	return text.length > maxChars ? `${text.slice(0, maxChars - 1)}\u2026` : text;
}

/** The provider's own slash commands as bounded durable evidence. The SDK owns
 * which commands exist (built-ins, skills, plugins, project commands); a
 * command whose UX is bound to the local terminal never reaches a chat menu. */
export function providerCommandCatalog(commands, terminalOnly = []) {
	if (!Array.isArray(commands)) return null;
	const hidden = new Set(
		Array.isArray(terminalOnly)
			? terminalOnly.filter((name) => typeof name === "string")
			: [],
	);
	const seen = new Set();
	const catalog = [];
	for (const command of commands) {
		if (catalog.length >= MAX_PROVIDER_COMMANDS) break;
		if (!command || typeof command !== "object") continue;
		const name = typeof command.name === "string" ? command.name.replace(/^\//u, "") : "";
		if (!SAFE_COMMAND_NAME.test(name) || hidden.has(name) || seen.has(name)) continue;
		seen.add(name);
		const description = clippedText(command.description, MAX_COMMAND_DESCRIPTION_CHARS);
		const argumentHint = clippedText(command.argumentHint, MAX_COMMAND_ARGUMENT_HINT_CHARS);
		const aliases = Array.isArray(command.aliases)
			? command.aliases
					.filter((alias) => typeof alias === "string" && SAFE_COMMAND_NAME.test(alias))
					.slice(0, MAX_COMMAND_ALIASES)
			: [];
		catalog.push({
			name,
			...(description ? { description } : {}),
			...(argumentHint ? { argumentHint } : {}),
			...(aliases.length > 0 ? { aliases } : {}),
		});
	}
	return { commands: catalog };
}

// Claude's permission modes in Dure's vocabulary; `auto` and `dontAsk` have
// no Dure selection.
const DURE_PERMISSION_MODES = new Map([
	["acceptEdits", "auto_edit"],
	["bypassPermissions", "skip_permissions"],
	["default", "default"],
	["plan", "plan"],
]);

/** A permission mode the running session reported changing to (Claude's
 * `system:status`), such as the mode it continues in once a plan is approved.
 * The raw provider mode stays beside Dure's, which is null when Dure has no
 * equivalent selection. */
export function providerPermissionModeEvidence(value) {
	if (typeof value !== "string" || !/^[A-Za-z]{1,32}$/u.test(value)) return null;
	return {
		permissionMode: DURE_PERMISSION_MODES.get(value) ?? null,
		providerPermissionMode: value,
	};
}

function adapterError(reason) {
	const error = new Error(`dure_claude_agent_sdk_${reason}`);
	error.code = "DURE_CLAUDE_AGENT_SDK_CONTRACT";
	return error;
}

// The legacy "Claude AI usage limit reached|<epoch>" result text; current
// CLIs use the pinned SDK's USAGE_LIMIT_ERROR_PREFIXES, which the runtime
// loader hands in so the list can never drift from the SDK. Only a bounded
// reason token crosses the boundary; the text itself never does.
const LEGACY_USAGE_LIMIT_RESULT_PREFIXES = Object.freeze([
	"Claude AI usage limit reached",
]);

// A provider reset further out than its longest window is not one.
const MAX_RESET_AHEAD_MS = 8 * 24 * 60 * 60 * 1000;

/** Unix seconds a provider reported for a limit reset, as milliseconds, or
 * undefined when absent or implausible. */
function resetMs(seconds) {
	if (!Number.isSafeInteger(seconds) || seconds <= 0) return undefined;
	const ms = seconds * 1000;
	return ms - Date.now() <= MAX_RESET_AHEAD_MS ? ms : undefined;
}

/** When the limit that refused the turn resets: the SDK's rejected rate-limit
 * reading first, then the legacy "Claude AI usage limit reached|<epoch>"
 * result. Only this number crosses the boundary, never the text. */
function usageLimitResetsAtMs(message, rejectedReading) {
	if (rejectedReading?.resetsAtMs !== undefined) return rejectedReading.resetsAtMs;
	const text = typeof message.result === "string" ? message.result : "";
	const [prefix, epoch] = text.split("|");
	return LEGACY_USAGE_LIMIT_RESULT_PREFIXES.includes(prefix) && /^\d{1,12}$/u.test(epoch ?? "")
		? resetMs(Number(epoch))
		: undefined;
}

function usageLimitResultPrefixes(sdkPrefixes) {
	return Object.freeze([
		...LEGACY_USAGE_LIMIT_RESULT_PREFIXES,
		...(Array.isArray(sdkPrefixes)
			? sdkPrefixes.filter((prefix) => typeof prefix === "string" && prefix)
			: []),
	]);
}

/** Classifies a failed result into the shared turn-failure vocabulary
 * (usage_limit | rate_limit | authentication_failed | context_window_exceeded
 * | provider_error) from the SDK's own typed signals first and the CLI's
 * usage-limit result text last. Claude labels a turn its usage window refuses
 * `rate_limit` too: the turn's rejected reading of that window, with no extra
 * usage carrying the account past it, says it is a usage limit (#2790). */
function turnFailureReason(message, signals, usageLimitPrefixes) {
	const assistantError = signals.lastAssistantError;
	const limit = signals.rejectedReading?.overage === false ? "usage_limit" : "rate_limit";
	if (
		assistantError === "authentication_failed" ||
		assistantError === "oauth_org_not_allowed"
	) {
		return "authentication_failed";
	}
	if (assistantError === "rate_limit") return limit;
	if (assistantError === "billing_error") return "usage_limit";
	if (message.terminal_reason === "blocking_limit") return "usage_limit";
	if (message.terminal_reason === "prompt_too_long") return "context_window_exceeded";
	const text = typeof message.result === "string" ? message.result : "";
	if (usageLimitPrefixes.some((prefix) => text.startsWith(prefix))) {
		return "usage_limit";
	}
	const status = message.api_error_status;
	// 402: the account is out of credits or over its plan, which another
	// account is not (#3246).
	if (status === 402) return "usage_limit";
	// Only 401 says the sign-in is gone: a 403 can be a policy, plan or region
	// refusal that signing in again cannot fix, as
	// `AgentTurnFailureReasonV1::from_http_status` reads it.
	if (status === 401) return "authentication_failed";
	if (status === 429) return limit;
	return "provider_error";
}

// Claude's words for a failed turn are a sentence or two; longer text is
// clipped, never refused, so the failure still records its cause.
const MAX_FAILURE_WORDS_CHARS = 1_000;
const PROVIDER_ERROR_CLASS = /^[a-z0-9_]{1,64}$/u;

// Error text can quote a proxy URL or a request header; the credential in
// it never leaves the driver.
const CREDENTIAL_PATTERNS = Object.freeze([
	[/\b([a-z][a-z0-9+.-]*:\/\/)[^\s/@]+@/giu, "$1***@"],
	[/\b(sk-ant-)[A-Za-z0-9_-]+/gu, "$1***"],
	[/\b(bearer\s+)[A-Za-z0-9._~+/=-]+/giu, "$1***"],
	[/\b((?:api[_-]?key|token|password|secret)=)[^\s&]+/giu, "$1***"],
]);

function withoutCredentials(text) {
	return CREDENTIAL_PATTERNS.reduce(
		(redacted, [pattern, replacement]) => redacted.replace(pattern, replacement),
		text,
	);
}

// The provider refuses a model the pinned Claude Code is too old for, in
// these words (Claude Code 2.1.234, #1230). The runtime is Dure's, so the
// fix is Dure's too; only the version it names crosses, as a fact.
const RUNTIME_TOO_OLD =
	/does not support this model; version (\d{1,4}\.\d{1,4}\.\d{1,6}) or newer is required/u;

/** What Claude itself reported for a failed turn: its error class, the HTTP
 * status of the request that failed, its own words, and the Claude Code
 * version the provider required when it refused the model for the pinned
 * one. Each is null when Claude gave none. The SDK's class can be just
 * `unknown`, so the rest is what tells the person the real cause. */
function turnFailureCause(message, assistantError) {
	const status = message.api_error_status;
	const words =
		typeof message.result === "string"
			? message.result
			: Array.isArray(message.errors)
				? message.errors.filter((entry) => typeof entry === "string").join(" ")
				: "";
	return Object.freeze({
		error:
			typeof assistantError === "string" && PROVIDER_ERROR_CLASS.test(assistantError)
				? assistantError
				: null,
		message: clippedText(withoutCredentials(words), MAX_FAILURE_WORDS_CHARS),
		requiredRuntimeVersion: RUNTIME_TOO_OLD.exec(words)?.[1] ?? null,
		status: Number.isSafeInteger(status) && status >= 100 && status <= 599 ? status : null,
	});
}

/** Why a turn failed, as its rejection carries it: the reason, Claude's own
 * cause and, at a limit, when that resets. `turn` holds what its main
 * thread reported: its newest assistant error and its rejected rate-limit
 * reading, with the reset that names. */
function turnFailure(message, turn, usageLimitPrefixes) {
	const reason = turnFailureReason(message, turn, usageLimitPrefixes);
	return {
		reason,
		providerCause: turnFailureCause(message, turn.lastAssistantError),
		...(reason === "usage_limit" || reason === "rate_limit"
			? { resetsAtMs: usageLimitResetsAtMs(message, turn.rejectedReading) }
			: {}),
	};
}

/** Whether a result reports that its turn failed. */
function resultFailed(message) {
	return message.is_error === true || message.subtype !== "success";
}

function object(value, reason) {
	if (!value || typeof value !== "object" || Array.isArray(value)) {
		throw adapterError(reason);
	}
	return value;
}

function timeout(value, fallback, reason) {
	value ??= fallback;
	if (!Number.isSafeInteger(value) || value < 1 || value > MAX_TIMEOUT_MS) {
		throw adapterError(reason);
	}
	return value;
}

function boundedString(value, reason, { nullable = false } = {}) {
	if (nullable && value === null) return null;
	if (
		typeof value !== "string" ||
		value.includes("\0") ||
		Buffer.byteLength(value, "utf8") > MAX_METADATA_STRING_BYTES
	) {
		throw adapterError(reason);
	}
	return value;
}

function exactVersion(value, reason) {
	if (typeof value !== "string" || !/^\d+\.\d+\.\d+$/u.test(value)) {
		throw adapterError(reason);
	}
	return value;
}

function operationToken(value, reason) {
	value = boundedString(value, reason);
	if (!SAFE_OPERATION_TOKEN.test(value)) throw adapterError(reason);
	return value;
}

function jsonValue(value, reason) {
	try {
		const source = JSON.stringify(value);
		if (typeof source !== "string") throw adapterError(reason);
		return JSON.parse(source);
	} catch (error) {
		if (error?.code === "DURE_CLAUDE_AGENT_SDK_CONTRACT") throw error;
		throw adapterError(reason);
	}
}

function fitToolEventPayload(kind, payload) {
	const candidates =
		kind === "tool_result"
			? [
					payload,
					{ ...payload, input: null },
					{ ...payload, output: null },
					{ ...payload, input: null, output: null },
				]
			: [payload, { ...payload, input: null }];
	for (const candidate of candidates) {
		if (fitsSharedClaudeSdkHostEvent(kind, candidate)) {
			return Object.freeze(candidate);
		}
	}
	throw adapterError("tool_event_too_large");
}

function toolResultError(value) {
	if (value === undefined) return false;
	if (typeof value !== "boolean") throw adapterError("tool_result_error_invalid");
	return value;
}

/** Keeps `text` on `turn` when it is a /compact, which the summary that
 * answers it names as its command. */
function noteCompactCommand(turn, clientMessageId, text) {
	const command = compactCommand(text);
	if (command) turn.compactCommands.push(Object.freeze({ clientMessageId, command }));
}

function deferred() {
	let reject;
	let resolve;
	let settled = false;
	const promise = new Promise((resolvePromise, rejectPromise) => {
		reject = (error) => {
			if (settled) return;
			settled = true;
			rejectPromise(error);
		};
		resolve = (value) => {
			if (settled) return;
			settled = true;
			resolvePromise(value);
		};
	});
	return { promise, reject, resolve };
}

function withTimeout(promise, milliseconds, reason) {
	let timer;
	const expired = new Promise((_, reject) => {
		timer = setTimeout(() => reject(adapterError(reason)), milliseconds);
		timer.unref?.();
	});
	return Promise.race([promise, expired]).finally(() => clearTimeout(timer));
}

function sdkPromptUuid(identity, clientMessageId) {
	const bytes = createHash("sha256")
		.update(identity.runtimeGeneration, "utf8")
		.update("\0", "utf8")
		.update(identity.queryEpoch, "utf8")
		.update("\0", "utf8")
		.update(clientMessageId, "utf8")
		.digest()
		.subarray(0, 16);
	bytes[6] = (bytes[6] & 0x0f) | 0x80;
	bytes[8] = (bytes[8] & 0x3f) | 0x80;
	const hex = bytes.toString("hex");
	return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

function streamText(value, reason, maxBytes = MAX_STREAM_DELTA_BYTES) {
	if (
		typeof value !== "string" ||
		value.includes("\0") ||
		Buffer.byteLength(value, "utf8") > maxBytes
	) {
		throw adapterError(reason);
	}
	return value;
}

function utf8Fragments(value) {
	value = streamText(value, "stream_delta_invalid");
	const bytes = Buffer.from(value, "utf8");
	if (bytes.length <= DELTA_FRAGMENT_MAX_BYTES) return [value];
	const fragments = [];
	let offset = 0;
	while (offset < bytes.length) {
		let end = Math.min(offset + DELTA_FRAGMENT_MAX_BYTES, bytes.length);
		if (end < bytes.length) {
			while (end > offset && (bytes[end] & 0xc0) === 0x80) end -= 1;
		}
		if (end === offset) throw adapterError("stream_delta_invalid");
		fragments.push(bytes.subarray(offset, end).toString("utf8"));
		offset = end;
	}
	return fragments;
}

class QueryInput {
	#closed = false;
	#pending;
	#waiter;

	push(value) {
		if (this.#closed) throw adapterError("input_closed");
		if (this.#pending !== undefined) throw adapterError("input_capacity_exceeded");
		if (this.#waiter) {
			const waiter = this.#waiter;
			this.#waiter = undefined;
			waiter({ done: false, value });
			return;
		}
		this.#pending = value;
	}

	close() {
		if (this.#closed) return;
		this.#closed = true;
		this.#pending = undefined;
		if (this.#waiter) {
			const waiter = this.#waiter;
			this.#waiter = undefined;
			waiter({ done: true });
		}
	}

	next() {
		if (this.#pending !== undefined) {
			const value = this.#pending;
			this.#pending = undefined;
			return Promise.resolve({ done: false, value });
		}
		if (this.#closed) return Promise.resolve({ done: true });
		if (this.#waiter) return Promise.reject(adapterError("input_reader_conflict"));
		return new Promise((resolve) => {
			this.#waiter = resolve;
		});
	}

	[Symbol.asyncIterator]() {
		return this;
	}
}

function queryBinding(value) {
	value = object(value, "binding_invalid");
	const processBinding = object(value.process, "process_binding_required");
	if (
		!isEndpoint(processBinding.relayEndpoint) ||
		typeof processBinding.relayCapability !== "string" ||
		processBinding.relayCapability.length < 16 ||
		processBinding.relayCapability.length > 256 ||
		/[\u0000-\u001f\u007f]/u.test(processBinding.relayCapability)
	) {
		throw adapterError("relay_binding_invalid");
	}
	return value;
}

function sdkEnvironment(binding, sdkVersion) {
	if (
		Object.hasOwn(binding.env, "CLAUDE_AGENT_SDK_VERSION") ||
		Object.hasOwn(binding.env, "CLAUDE_CODE_ENTRYPOINT") ||
		(Object.hasOwn(binding.env, "DISABLE_AUTOUPDATER") &&
			binding.env.DISABLE_AUTOUPDATER !== "1")
	) {
		throw adapterError("reserved_environment_conflict");
	}
	return Object.freeze({
		...binding.env,
		CLAUDE_AGENT_SDK_VERSION: sdkVersion,
		CLAUDE_CODE_ENTRYPOINT: SDK_ENTRYPOINT,
		DISABLE_AUTOUPDATER: "1",
	});
}

function sessionSettings(binding) {
	const settings = {};
	if (binding.launchSettings !== undefined) {
		const launchSettings = object(binding.launchSettings, "launch_settings_invalid");
		for (const key of Object.keys(launchSettings)) {
			if (key !== "env") throw adapterError("launch_settings_invalid");
		}
		if (launchSettings.env !== undefined) {
			const rawEnv = object(launchSettings.env, "launch_settings_invalid");
			const settingsEnv = {};
			for (const [key, entry] of Object.entries(rawEnv)) {
				if (
					!/^[A-Za-z_][A-Za-z0-9_]*$/u.test(key) ||
					typeof entry !== "string" ||
					entry.includes("\0") ||
					key === "CLAUDE_AGENT_SDK_VERSION" ||
					key === "CLAUDE_CODE_ENTRYPOINT" ||
					(key === "DISABLE_AUTOUPDATER" && entry !== "1")
				) {
					throw adapterError("launch_settings_invalid");
				}
				settingsEnv[key] = entry;
			}
			if (Object.keys(settingsEnv).length > 0) {
				settings.env = settingsEnv;
			}
		}
	}
	if (binding.autoMemoryDirectory) {
		settings.autoMemoryDirectory = binding.autoMemoryDirectory;
	}
	return Object.keys(settings).length > 0 ? settings : undefined;
}

function validateLaunchEnvironment(value, expected) {
	value = object(value, "spawn_environment_invalid");
	for (const [key, expectedValue] of Object.entries(expected)) {
		if (value[key] !== expectedValue) throw adapterError("spawn_environment_mismatch");
	}
	for (const [key, entry] of Object.entries(value)) {
		const addedBySdk = !Object.hasOwn(expected, key);
		const sdkValue = SDK_ADDED_ENVIRONMENT.get(key);
		if (
			addedBySdk &&
			(sdkValue === undefined || (sdkValue !== null && entry !== sdkValue))
		) {
			throw adapterError("spawn_environment_mismatch");
		}
		if (
			typeof entry !== "string" ||
			entry.includes("\0") ||
			(addedBySdk && Buffer.byteLength(entry, "utf8") > MAX_TRACE_CONTEXT_BYTES)
		) {
			throw adapterError("spawn_environment_invalid");
		}
	}
}

function validateSpawnOptions(value, binding, expectedEnvironment, runtime) {
	value = object(value, "spawn_options_invalid");
	if (value.command !== runtime.executablePath) {
		throw adapterError("spawn_command_mismatch");
	}
	if (value.cwd !== binding.cwd) throw adapterError("spawn_cwd_mismatch");
	if (!Array.isArray(value.args) || value.args.length > MAX_LAUNCH_ARGUMENTS) {
		throw adapterError("spawn_arguments_invalid");
	}
	let argumentBytes = 0;
	for (const argument of value.args) {
		if (typeof argument !== "string" || argument.includes("\0")) {
			throw adapterError("spawn_arguments_invalid");
		}
		const bytes = Buffer.byteLength(argument, "utf8");
		if (bytes > MAX_LAUNCH_ARGUMENT_BYTES) throw adapterError("spawn_arguments_invalid");
		argumentBytes += bytes;
	}
	if (argumentBytes > MAX_LAUNCH_ARGUMENT_TOTAL_BYTES) {
		throw adapterError("spawn_arguments_invalid");
	}
	if (!value.signal || typeof value.signal.addEventListener !== "function") {
		throw adapterError("spawn_signal_invalid");
	}
	validateLaunchEnvironment(value.env, expectedEnvironment);
	return value;
}

function validateSpawnedProcess(value) {
	if (
		!value ||
		typeof value !== "object" ||
		!value.stdin ||
		!value.stdout ||
		typeof value.kill !== "function" ||
		typeof value.once !== "function" ||
		typeof value.off !== "function" ||
		typeof value.recordHostFailure !== "function"
	) {
		throw adapterError("spawned_process_invalid");
	}
	return value;
}

// A result totals all requests, including tools and subagents. Only the
// last main assistant message describes the context still in the window.
function requestTokens({ usage, final }) {
	const parts = [
		final?.input_tokens ?? usage?.input_tokens,
		final?.output_tokens ?? usage?.output_tokens,
		final?.cache_creation_input_tokens ?? usage?.cache_creation_input_tokens ?? 0,
		final?.cache_read_input_tokens ?? usage?.cache_read_input_tokens ?? 0,
	];
	if (parts.every((n) => Number.isSafeInteger(n) && n >= 0)) {
		return parts.reduce((sum, n) => sum + n, 0);
	}
}

// A pick can arrive between the start of a request and its assistant
// message. Prefer that stream's window when both names have the same API id.
function contextRequest(turn, current, { id, model, usage }) {
	if (typeof model !== "string") return;
	const api = model.split("[", 1)[0];
	const started = turn.mainMessageId === id ? turn.streamModel : undefined;
	const name = [started, current].find((value) => value?.split("[", 1)[0] === api)
		?? turn.earlierModels?.get(api);
	if (name) return { id, model: name, usage };
}

function contextUsage(request, models) {
	if (!request?.model || !models || typeof models !== "object" || Array.isArray(models)) return;
	const { model } = request;
	const usedTokens = request.usedTokens ?? requestTokens(request);
	if (!Number.isSafeInteger(usedTokens) || usedTokens < 0 || !Object.hasOwn(models, model)) return;
	const capacityTokens = models[model]?.contextWindow;
	if (!Number.isSafeInteger(capacityTokens) || capacityTokens <= 0) return;
	return { model, capacityTokens, usedTokens };
}

function resultSummary(message, sdkUserMessageId, signals, usageLimitPrefixes) {
	const isError = resultFailed(message);
	const number = (value, reason) => {
		if (typeof value !== "number" || !Number.isFinite(value) || value < 0) {
			throw adapterError(reason);
		}
		return value;
	};
	const integer = (value, reason) => {
		if (!Number.isSafeInteger(value) || value < 0) throw adapterError(reason);
		return value;
	};
	return Object.freeze({
		durationApiMs: number(message.duration_api_ms, "result_duration_invalid"),
		durationMs: number(message.duration_ms, "result_duration_invalid"),
		// Present only on failure, so a successful summary keeps its shape.
		...(isError
			? {
					failureReason: turnFailureReason(message, signals, usageLimitPrefixes),
				}
			: {}),
		isError,
		numTurns: integer(message.num_turns, "result_turn_count_invalid"),
		providerSessionId: boundedString(message.session_id, "provider_session_id_invalid"),
		sdkUserMessageId,
		stopReason: boundedString(message.stop_reason, "result_stop_reason_invalid", {
			nullable: true,
		}),
		subtype: boundedString(message.subtype, "result_subtype_invalid"),
		totalCostUsd: number(message.total_cost_usd, "result_cost_invalid"),
	});
}

/** Whether `message` is Claude at work on its main thread: the init it
 * starts every turn with, its reply as it streams or once it is complete, or
 * a turn's result. A background subagent's messages name the tool call that
 * started it, and the level of background tasks is no work of a turn. */
function mainThreadWork(message) {
	if (!message || typeof message !== "object") return false;
	switch (message.type) {
		case "system":
			return message.subtype === "init";
		case "result":
			return true;
		case "assistant":
		case "stream_event":
			return message.parent_tool_use_id === null;
		default:
			return false;
	}
}

function mainToolResultBlocks(message) {
	if (message.parent_tool_use_id !== null || message.isReplay === true) return [];
	const content = message.message?.content;
	return Array.isArray(content)
		? content.filter(
				(block) =>
					block &&
					typeof block === "object" &&
					!Array.isArray(block) &&
					block.type === "tool_result",
			)
		: [];
}

/** The results, in a main-thread user message, of the tool calls the turn
 * started. A call Claude started in a turn of its own, before the host turn
 * began, is not the turn's; its result stays provider evidence. */
function turnToolResults(message, turn) {
	const blocks = mainToolResultBlocks(message);
	const results = blocks.flatMap((block) => {
		const toolCallId = operationToken(block.tool_use_id, "tool_call_id_invalid");
		const tool = turn.tools.get(toolCallId);
		return tool ? [{ block, tool, toolCallId }] : [];
	});
	const resultOverride =
		blocks.length === 1 && results.length === 1 && message.tool_use_result !== undefined
			? jsonValue(message.tool_use_result, "tool_output_invalid")
			: undefined;
	return results.map(({ block, tool, toolCallId }) =>
		fitToolEventPayload("tool_result", {
			...tool,
			isError: toolResultError(block.is_error),
			output:
				resultOverride === undefined
					? jsonValue(block.content ?? null, "tool_output_invalid")
					: resultOverride,
			parentToolUseId: null,
			toolCallId,
		}),
	);
}

function interruptMessageIds(value, reason) {
	if (!Array.isArray(value) || value.length > 128) throw adapterError(reason);
	return Object.freeze(
		value.map((messageId) => {
			messageId = boundedString(messageId, reason, { nullable: false });
			if (!SAFE_OPERATION_TOKEN.test(messageId)) throw adapterError(reason);
			return messageId;
		}),
	);
}

function interruptReceipt(value) {
	if (value === undefined) {
		return Object.freeze({
			cancelledMessageIds: Object.freeze([]),
			receiptAvailable: false,
			stillQueuedMessageIds: Object.freeze([]),
		});
	}
	value = object(value, "interrupt_receipt_invalid");
	return Object.freeze({
		cancelledMessageIds:
			value.cancelled === undefined
				? Object.freeze([])
				: interruptMessageIds(value.cancelled, "interrupt_receipt_invalid"),
		receiptAvailable: true,
		stillQueuedMessageIds: interruptMessageIds(
			value.still_queued,
			"interrupt_receipt_invalid",
		),
	});
}

export function createClaudeAgentSdkQueryFactory({
	claudeCodeVersion,
	closeTimeoutMs,
	createRelaySpawner = createClaudeRelaySpawner,
	initializationTimeoutMs,
	promptWaitingAfterMs,
	reportedTaskGraceMs,
	runtimeArtifact,
	sdkVersion,
	startup,
	turnSettingsTimeoutMs,
	usageLimitErrorPrefixes = [],
} = {}) {
	const usageLimitPrefixes = usageLimitResultPrefixes(usageLimitErrorPrefixes);
	claudeCodeVersion = exactVersion(claudeCodeVersion, "claude_code_version_invalid");
	sdkVersion = exactVersion(sdkVersion, "sdk_version_invalid");
	const configuredRuntime = claudeRuntimeArtifactDescriptor(runtimeArtifact);
	if (
		configuredRuntime.claudeCodeVersion !== claudeCodeVersion ||
		configuredRuntime.sdkVersion !== sdkVersion
	) {
		throw adapterError("runtime_version_mismatch");
	}
	initializationTimeoutMs = timeout(
		initializationTimeoutMs,
		DEFAULT_INITIALIZATION_TIMEOUT_MS,
		"initialization_timeout_invalid",
	);
	closeTimeoutMs = timeout(closeTimeoutMs, DEFAULT_CLOSE_TIMEOUT_MS, "close_timeout_invalid");
	promptWaitingAfterMs = timeout(
		promptWaitingAfterMs,
		PROMPT_WAITING_AFTER_MS,
		"prompt_waiting_after_invalid",
	);
	reportedTaskGraceMs = timeout(
		reportedTaskGraceMs,
		DEFAULT_REPORTED_TASK_GRACE_MS,
		"reported_task_grace_invalid",
	);
	turnSettingsTimeoutMs = timeout(
		turnSettingsTimeoutMs,
		DEFAULT_TURN_SETTINGS_TIMEOUT_MS,
		"turn_settings_timeout_invalid",
	);
	if (typeof startup !== "function") throw adapterError("startup_export_required");
	if (typeof createRelaySpawner !== "function") throw adapterError("relay_spawner_required");

	// `ownTurn` hears of each turn Claude begins by itself, with its ID and
	// the promise of its end, as `startTurn` returns a host turn's; Claude's
	// stream goes on once the promise `ownTurn` returns settles.
	return async ({ binding: rawBinding, emit, onCompaction, ownTurn, signal, terminal }) => {
		const binding = queryBinding(rawBinding);
		const runtime = attestClaudeRuntimeArtifact(runtimeArtifact);
		if (
			typeof emit !== "function" ||
			typeof ownTurn !== "function" ||
			typeof terminal !== "function"
		) {
			throw adapterError("host_callbacks_invalid");
		}
		if (!signal || typeof signal.addEventListener !== "function") {
			throw adapterError("host_signal_invalid");
		}

		const input = new QueryInput();
		const exited = deferred();
		const abortController = new AbortController();
		const environment = sdkEnvironment(binding, sdkVersion);
		const relaySpawner = createRelaySpawner({
			endpoint: binding.process.relayEndpoint,
			identity: binding.identity,
			launchCapability: binding.process.relayCapability,
		});
		if (typeof relaySpawner !== "function") throw adapterError("relay_spawner_invalid");

		// The turn Claude runs now: one the host started, or one Claude began
		// by itself.
		let activeTurn;
		const setCompacting = (began) => {
			if (!activeTurn || began === (activeTurn.compactingSinceMs !== undefined)) return;
			activeTurn.compactingSinceMs = began ? Date.now() : undefined;
			onCompaction?.(activeTurn.compactingSinceMs ?? null);
		};
		// Claude begins no turn of its own before a prompt has reached it.
		let promptSent = false;
		// Why the host closes the session, once it does: "planned", or the
		// failure it closes on.
		let closing = null;
		let initialized = false;
		let providerSessionId = binding.providerSessionId;
		let sdkQuery;
		let spawnedProcess;
		let stopPromise;
		let streamMessageId = null;
		let terminalDelivered = false;
		let warmQuery;
		const interactions = createClaudeQueryInteractionBroker({
			activeTurn: () => activeTurn,
			emit: (kind, payload) => {
				if (kind === "interaction_requested" && activeTurn) setCompacting(false);
				return emit(kind, payload);
			},
			identity: binding.identity,
		});

		const createTurn = ({ clientMessageId, own, sdkUserMessageId }) => {
			const turn = {
				...deferred(),
				clientMessageId,
				finalAssistantTextBlock: null,
				// The /compact commands sent into the turn, its own prompt
				// and each steer, that no summary has answered yet.
				compactCommands: [],
				// A turn Claude began by itself, which no prompt of the
				// host's started.
				own,
				// Every prompt sent into this turn, its own and each steer;
				// Claude's results for the turn name one of them. The turn
				// ends at a result only once Claude has taken up each of them.
				prompts: createTurnPrompts({
					emit,
					isCurrent: () => activeTurn === turn && !closing && !terminalDelivered,
					waitingAfterMs: promptWaitingAfterMs,
				}),
				sdkUserMessageId,
				tools: new Map(),
			};
			return turn;
		};
		// Claude began a turn by itself with none open: a background task it
		// started reported back, or a wakeup it scheduled fired. It runs as a
		// turn the host started does, under an ID of its own. The host hears
		// of it before Claude's stream goes on, so the turn begins after the
		// one before it ended and holds all Claude says in it.
		const openOwnTurn = () => {
			sendOwedTurnSettings();
			settleReportedTask();
			const turn = createTurn({
				clientMessageId: `provider-turn-${randomUUID()}`,
				own: true,
				sdkUserMessageId: null,
			});
			activeTurn = turn;
			return ownTurn({ clientMessageId: turn.clientMessageId, completion: turn.promise });
		};
		// A result that does not end the turn leaves it open for a later
		// answer; what was said before that result is not the turn's answer.
		// The turn goes on after a result. Its event names the messages that
		// result answers: Work shows each answer only to who sent them.
		const awaitLaterAnswer = (turn, failed) => {
			turn.finalAssistantTextBlock = null;
			turn.lastAssistantError = undefined;
			const answered = turn.prompts.answered();
			return answered.length > 0 ? { answered, failed } : {};
		};
		const rejectActiveTurn = (error) => {
			if (!activeTurn) return;
			const turn = activeTurn;
			setCompacting(false);
			activeTurn = undefined;
			turn.prompts.close();
			turn.reject(error);
		};
		const deliverTerminal = (value) => {
			if (terminalDelivered) return;
			terminalDelivered = true;
			interactions.cancelAll("query_exited", { emitEvents: !signal.aborted });
			rejectActiveTurn(adapterError("query_exited_during_turn"));
			try {
				terminal(value);
			} finally {
				exited.resolve(value);
			}
		};
		// Claude's exit ends the session at once, and the stream loop reads no
		// further. No whole line Claude wrote is lost by that: the relay sends
		// the exit only after the host's stream took the last of Claude's
		// output, and the SDK and this driver handle those lines before the
		// host reads the relay again (#3633).
		const processExit = (code, exitSignal) => {
			if ((code === null) === (exitSignal === null)) {
				deliverTerminal({ reason: "process_exit_invalid" });
				return;
			}
			// A planned close (a switch, an idle stop) ends the session as
			// planned, whatever status Claude Code exits with on it (#2790).
			deliverTerminal(closing === "planned" ? { reason: "closed" } : { code, signal: exitSignal });
		};
		const processError = () => deliverTerminal({ reason: "relay_transport_error" });
		// Dure's side ends the session on its own failure. The relay ends with
		// a failure status that names it, so the session's record says why
		// rather than reading as a stop the host asked for.
		const recordHostFailure = (reason) => spawnedProcess?.recordHostFailure(reason);
		const spawnClaudeCodeProcess = (options) => {
			if (spawnedProcess) throw adapterError("spawn_repeated");
			validateSpawnOptions(options, binding, environment, runtime);
			spawnedProcess = validateSpawnedProcess(
				relaySpawner({
					...options,
					commandIdentity: runtime.executableIdentity,
				}),
			);
			spawnedProcess.once("exit", processExit);
			spawnedProcess.once("error", processError);
			return spawnedProcess;
		};

		const validateSession = (message) => {
			if (message.session_id === undefined) return;
			const sessionId = boundedString(message.session_id, "provider_session_id_invalid");
			if (providerSessionId !== null && providerSessionId !== sessionId) {
				throw adapterError("provider_session_id_mismatch");
			}
			providerSessionId = sessionId;
		};
		const emitFragments = (kind, text, payload) => {
			const fragments = utf8Fragments(text);
			for (let fragmentIndex = 0; fragmentIndex < fragments.length; fragmentIndex += 1) {
				emit(kind, {
					...payload,
					finalFragment: fragmentIndex === fragments.length - 1,
					fragmentIndex,
					text: fragments[fragmentIndex],
				});
			}
		};
		// The provider records a prompt under the uuid it was sent with. The
		// timeline keeps that id beside the prompt, so a provider history read
		// later meets the prompt instead of showing it twice.
		const emitUserMessage = (clientMessageId, providerMessageId) =>
			emit("provider_user_message", { clientMessageId, providerMessageId });
		// The CLI reads every prompt, a turn's own and each steer, from one
		// streaming input, under the uuid it was sent with.
		const pushPrompt = (sdkUserMessageId, text) =>
			input.push(
				Object.freeze({
					message: Object.freeze({
						content: Object.freeze([Object.freeze({ text, type: "text" })]),
						role: "user",
					}),
					parent_tool_use_id: null,
					session_id: providerSessionId ?? "",
					type: "user",
					uuid: sdkUserMessageId,
				}),
			);
		const handleStreamEvent = (message) => {
			const event = object(message.event, "stream_event_invalid");
			switch (event.type) {
				case "message_start": {
					const providerMessage = object(event.message, "stream_message_start_invalid");
					streamMessageId = boundedString(
						providerMessage.id,
						"provider_message_id_invalid",
					);
					if (activeTurn && message.parent_tool_use_id === null) {
						activeTurn.finalAssistantTextBlock = null;
						activeTurn.mainMessageId = streamMessageId;
						activeTurn.streamModel = mainModel;
					}
					break;
				}
				case "content_block_start": {
					if (!Number.isSafeInteger(event.index) || event.index < 0) {
						throw adapterError("stream_block_index_invalid");
					}
					const contentBlock = object(event.content_block, "stream_content_block_invalid");
					if (activeTurn && message.parent_tool_use_id === null) {
						if (contentBlock.type === "text") {
							activeTurn.finalAssistantTextBlock = {
								blockIndex: event.index,
								providerMessageId: streamMessageId,
								textObserved: false,
							};
							if (contentBlock.text !== "") {
								emitFragments("assistant_delta", contentBlock.text, {
									blockIndex: event.index,
									parentToolUseId: null,
									providerMessageId: streamMessageId,
								});
								activeTurn.finalAssistantTextBlock.textObserved = true;
							}
						} else {
							activeTurn.finalAssistantTextBlock = null;
						}
					}
					break;
				}
				case "content_block_delta": {
					const delta = object(event.delta, "stream_delta_invalid");
					if (!Number.isSafeInteger(event.index) || event.index < 0) {
						throw adapterError("stream_block_index_invalid");
					}
					const common = {
						blockIndex: event.index,
						parentToolUseId:
							message.parent_tool_use_id === null
								? null
								: boundedString(message.parent_tool_use_id, "parent_tool_use_id_invalid"),
						providerMessageId: streamMessageId,
					};
					if (delta.type === "text_delta") {
						emitFragments("assistant_delta", delta.text, common);
						if (activeTurn && common.parentToolUseId === null) {
							if (
								!activeTurn.finalAssistantTextBlock ||
								activeTurn.finalAssistantTextBlock.providerMessageId !==
									common.providerMessageId ||
								activeTurn.finalAssistantTextBlock.blockIndex !== event.index
							) {
								activeTurn.finalAssistantTextBlock = {
									blockIndex: event.index,
									providerMessageId: common.providerMessageId,
									textObserved: false,
								};
							}
							if (delta.text.length > 0) {
								activeTurn.finalAssistantTextBlock.textObserved = true;
							}
						}
					} else if (delta.type === "thinking_delta") {
						emitFragments("reasoning_delta", delta.thinking, common);
					}
					break;
				}
				case "message_delta":
					if (message.parent_tool_use_id === null && activeTurn?.mainMessageId &&
						activeTurn.lastRequest?.id === activeTurn.mainMessageId) {
						activeTurn.lastRequest.final = event.usage;
					}
					break;
				case "message_stop":
					if (activeTurn && message.parent_tool_use_id === null) activeTurn.mainMessageId = null;
					streamMessageId = null;
					break;
				default:
					break;
			}
		};
		let terminalSlashCommands = [];
		// The provider's live background tasks, as its last level signal
		// listed them. The level is per process: this query's process starts
		// with none, and every membership change replaces the whole set.
		let backgroundTaskCount = 0;
		// The model and effort this Query's selection names: what it started
		// with, or the pick made since.
		let turnEffort = binding.effort ?? null;
		let turnModel = binding.model ?? null;
		// The session names the window, including [1m]. The API message omits it.
		let mainModel;
		let sessionModels = [];
		const noteModelPick = (value) => {
			const resolved = sessionModels.find((entry) => entry.value === value)?.resolvedModel;
			const model = resolved || (value.startsWith("claude-") ? value : undefined);
			if (!model || model === mainModel) return;
			if (activeTurn && mainModel) {
				activeTurn.earlierModels ??= new Map();
				activeTurn.earlierModels.set(mainModel.split("[", 1)[0], mainModel);
			}
			mainModel = model;
		};
		// The settings a pick has sent the session, and whether the session has
		// yet to answer for the last of them: it is then sent them all again,
		// by the next pick and when its next turn starts.
		const toldTurnSettings = {};
		let turnSettingsOwed = false;
		let turnSettingsRequests = 0;
		const sendTurnSettings = async (settings) => {
			const request = ++turnSettingsRequests;
			turnSettingsOwed = true;
			await withTimeout(
				sdkQuery.applyFlagSettings(settings),
				turnSettingsTimeoutMs,
				"turn_settings_timeout",
			);
			if (request === turnSettingsRequests) {
				turnSettingsOwed = false;
				if (settings.model) noteModelPick(settings.model);
			}
		};
		// A session that has yet to answer for a pick is sent all it was told,
		// ahead of what its next turn says to Claude.
		const sendOwedTurnSettings = () => {
			if (turnSettingsOwed) void sendTurnSettings({ ...toldTurnSettings }).catch(() => {});
		};
		// A background task reported back to Claude, and Claude has not begun
		// a turn on the report yet: until it does, the task still counts as
		// running, so the agent never reads waiting in between (#2836). Claude
		// begins that turn at once at rest, or right after the turn the report
		// came in, so the grace runs from then. A report that begins no turn,
		// or that Claude took into the running turn, counts for the grace at
		// most. Null while the turn the report came in runs.
		let reportedTask;
		const settleReportedTask = () => {
			clearTimeout(reportedTask);
			reportedTask = undefined;
		};
		const holdReportedTask = () => {
			settleReportedTask();
			if (activeTurn) {
				reportedTask = null;
				return;
			}
			reportedTask = setTimeout(settleReportedTask, reportedTaskGraceMs);
			reportedTask.unref?.();
		};
		// What set off the compaction whose summary comes next: Claude
		// streams the boundary, then the summary as a synthetic user message.
		// Undefined while none is under way, null when the boundary says
		// nothing of it.
		let compaction;
		const emitConversationSummary = (message) => {
			const trigger = compaction ?? undefined;
			compaction = undefined;
			const recorded = message.message?.content;
			const text =
				typeof recorded === "string"
					? recorded
					: Array.isArray(recorded)
						? recorded.map((block) => (block?.type === "text" ? block.text : "")).join("")
						: "";
			// A compaction the person asked for answers the oldest /compact
			// sent into the turn, its own prompt or a steer, that none has
			// answered yet; any other is the turn's.
			const asked =
				trigger === "manual"
					? activeTurn?.compactCommands.shift()
					: undefined;
			const command = asked?.command;
			const clientMessageId = asked?.clientMessageId ?? activeTurn?.clientMessageId ?? null;
			const summary = fittedSummary(
				conversationSummary({ command, markdown: claudeSummaryText(text), trigger }),
				(fitted) =>
					fitsSharedClaudeSdkHostEvent("conversation_summary", {
						clientMessageId,
						summary: fitted,
					}),
			);
			emit("conversation_summary", { clientMessageId, summary });
		};
		const emitCommandCatalog = (commands) => {
			if (terminalDelivered) return;
			const catalog = providerCommandCatalog(commands, terminalSlashCommands);
			if (!catalog || !fitsSharedClaudeSdkHostEvent("provider_commands", catalog)) return;
			try {
				emit("provider_commands", catalog);
			} catch {
				// Command evidence is advisory; it never fails the live stream.
			}
		};
		const handleMessage = (rawMessage) => {
			const message = object(rawMessage, "message_invalid");
			boundedString(message.type, "message_type_invalid");
			validateSession(message);
			// Status is a live Query fact. Keep it off the replay stream and
			// forget it with this turn, even if no compact boundary arrives.
			if (message.type === "system" && message.subtype === "status" && "status" in message) {
				setCompacting(message.status === "compacting" && !message.compact_result);
			} else if (message.parent_tool_use_id == null && (message.subtype === "compact_boundary" ||
				["assistant", "stream_event", "user", "result", "tool_progress"].includes(message.type))) {
				setCompacting(false);
			}
			if (message.type === "system" && message.subtype === "init") {
				if (!spawnedProcess) throw adapterError("initialize_before_spawn");
				// Claude starts every turn with an init that names the directory
				// its shell is in now, which a `cd` in a tool call moves. Where
				// the session runs is the spawn's cwd, checked before launch.
				if (message.claude_code_version !== claudeCodeVersion) {
					throw adapterError("initialize_claude_code_version_mismatch");
				}
				const snapshot = Object.freeze({
					apiKeySource: boundedString(message.apiKeySource, "initialize_api_key_source_invalid"),
					claudeCodeVersion,
					cwd: binding.cwd,
					model: boundedString(message.model, "initialize_model_invalid"),
					permissionMode: boundedString(
						message.permissionMode,
						"initialize_permission_mode_invalid",
					),
					providerSessionId,
				});
				mainModel = snapshot.model;
				emit("provider_session_initialized", snapshot);
				initialized = true;
				// The provider owns which models and efforts exist; publish its
				// catalog as durable evidence so pickers never depend on a local
				// hardcoded list. Resolves from the cached initialize handshake.
				void Promise.resolve()
					.then(() =>
						typeof sdkQuery?.supportedModels === "function"
							? sdkQuery.supportedModels()
							: undefined,
					)
					.then((models) => {
						if (!Array.isArray(models) || models.length === 0) return;
						const catalog = models.slice(0, 32).flatMap((model) => {
							if (!model || typeof model !== "object") return [];
							const value = typeof model.value === "string" ? model.value : null;
							if (!value) return [];
							return [
								{
									value,
									...(typeof model.resolvedModel === "string"
										? { resolvedModel: model.resolvedModel }
										: {}),
									displayName:
										typeof model.displayName === "string"
											? model.displayName
											: value,
									// `default` is the model a launch without a model gets.
									...(value === "default" ? { isDefault: true } : {}),
									supportsEffort: model.supportsEffort === true,
									supportedEffortLevels: Array.isArray(
										model.supportedEffortLevels,
									)
										? model.supportedEffortLevels.filter(
												(level) => typeof level === "string",
											)
										: [],
								},
							];
						});
						sessionModels = catalog;
						if (catalog.length > 0) {
							emit("provider_catalog", { models: catalog });
						}
					})
					.catch(() => {});
				// Slash commands follow the same rule: the composer lists only
				// what this provider session reported it can run.
				terminalSlashCommands = Array.isArray(message.terminal_slash_commands)
					? message.terminal_slash_commands
					: [];
				void Promise.resolve()
					.then(() =>
						typeof sdkQuery?.supportedCommands === "function"
							? sdkQuery.supportedCommands()
							: undefined,
					)
					.then((commands) => emitCommandCatalog(commands))
					.catch(() => {});
				// ultracode rides the session settings channel, not the effort
				// flag: xhigh was already applied at spawn, and the standing
				// orchestration mode follows once the session is live. A pick
				// since decides whether it still does.
				if (turnEffort === "ultracode") {
					void Promise.resolve()
						.then(() =>
							typeof sdkQuery?.applyFlagSettings === "function"
								? sdkQuery.applyFlagSettings({ ultracode: true })
								: undefined,
						)
						.catch(() => {});
				}
				return;
			}
			if (message.type === "system" && message.subtype === "task_notification" && promptSent) {
				holdReportedTask();
			}
			if (message.type === "system" && message.subtype === "background_tasks_changed") {
				// Replace, never pair task_started/task_notification edges: a
				// missed edge must not leave work that ended counted as running.
				if (Array.isArray(message.tasks)) {
					backgroundTaskCount = Math.min(message.tasks.length, MAX_BACKGROUND_TASKS);
				}
				return;
			}
			if (message.type === "system" && message.subtype === "commands_changed") {
				// The SDK pushes the full replacement list mid-session.
				emitCommandCatalog(message.commands);
				return;
			}
			if (
				message.type === "system" &&
				message.subtype === "status" &&
				message.permissionMode !== undefined
			) {
				// Claude reports each permission mode change, such as leaving plan
				// mode once its plan is approved; the pane's selection follows it.
				const evidence = providerPermissionModeEvidence(message.permissionMode);
				if (evidence && !terminalDelivered) {
					try {
						emit("provider_permission_mode", evidence);
					} catch {
						// Mode evidence is advisory; it never fails the live stream.
					}
				}
			}
			if (message.type === "system" && message.subtype === "compact_boundary") {
				compaction = compactionTrigger(message.compact_metadata?.trigger) ?? null;
				if (activeTurn) {
					const usedTokens = message.compact_metadata?.post_tokens;
					activeTurn.lastRequest = Number.isSafeInteger(usedTokens) && usedTokens >= 0
						? { usedTokens, model: mainModel }
						: undefined;
				}
			}
			if (
				message.type === "user" &&
				message.isSynthetic === true &&
				message.parent_tool_use_id === null &&
				compaction !== undefined
			) {
				emitConversationSummary(message);
				return;
			}
			if (message.type === "stream_event") {
				handleStreamEvent(message);
				return;
			}
			if (message.type === "assistant") {
				const providerMessage = object(message.message, "assistant_message_invalid");
				if (!Array.isArray(providerMessage.content)) {
					throw adapterError("assistant_content_invalid");
				}
				const providerMessageId = boundedString(
					providerMessage.id,
					"provider_message_id_invalid",
				);
				const parentToolUseId =
					message.parent_tool_use_id === null
						? null
						: boundedString(message.parent_tool_use_id, "parent_tool_use_id_invalid");
				if (activeTurn && parentToolUseId === null) {
					for (const block of providerMessage.content) {
						if (
							!block ||
							typeof block !== "object" ||
							Array.isArray(block) ||
							block.type !== "tool_use"
						) {
							continue;
						}
						const toolCallId = operationToken(block.id, "tool_call_id_invalid");
						if (
							!activeTurn.tools.has(toolCallId) &&
							activeTurn.tools.size >= MAX_ACTIVE_TOOL_CALLS
						) {
							throw adapterError("active_tool_limit_exceeded");
						}
						const started = fitToolEventPayload("tool_started", {
							input: jsonValue(block.input, "tool_input_invalid"),
							name: boundedString(block.name, "tool_name_invalid"),
							parentToolUseId: null,
							providerMessageId,
							toolCallId,
						});
						const tool = Object.freeze({
							input: started.input,
							name: started.name,
							providerMessageId,
						});
						activeTurn.tools.set(toolCallId, tool);
						emit("tool_started", started);
					}
				}
				// The SDK's per-message error enum is the strongest signal for why
				// the turn is about to fail; the result message repeats none of it.
				// Only the main thread's newest message counts: a subagent's or an
				// earlier retried failure must not label an unrelated stop. The
				// turn's failure carries it with Claude's words, not this message.
				if (activeTurn && parentToolUseId === null) {
					if (!message.error && providerMessage.model !== "<synthetic>") {
						activeTurn.lastRequest = contextRequest(activeTurn, mainModel, providerMessage);
					}
					activeTurn.lastAssistantError =
						typeof message.error === "string" ? message.error : undefined;
				}
				emit("assistant_message_completed", {
					blockCount: providerMessage.content.length,
					parentToolUseId,
					providerMessageId,
					providerSessionId,
				});
				return;
			}
			if (message.type === "user" && activeTurn) {
				const completed = turnToolResults(message, activeTurn);
				if (completed.length > 0) {
					activeTurn.finalAssistantTextBlock = null;
					for (const result of completed) {
						activeTurn.tools.delete(result.toolCallId);
						emit("tool_result", result);
					}
					return;
				}
			}
			// A rejected reading is a usage window that refuses the account's
			// turns, with its reset, unless extra usage carries it past the
			// window; a later allowed reading means it no longer does.
			if (message.type === "rate_limit_event" && activeTurn) {
				const info = message.rate_limit_info;
				activeTurn.rejectedReading =
					info?.status === "rejected"
						? {
								overage: info.isUsingOverage === true || info.overageInUse === true,
								resetsAtMs: resetMs(info.resetsAt),
							}
						: undefined;
			}
			// Claude reports each prompt it queued as started once it folds the
			// prompt into the running turn or begins a turn for it, or as
			// cancelled; either way that prompt is no longer owed a turn of its own.
			if (message.type === "command_lifecycle" && activeTurn) {
				if (message.state === "queued") activeTurn.prompts.queued(message.command_uuid);
				else {
					activeTurn.prompts.settle(
						message.command_uuid,
						message.state === "cancelled" ? "canceled" : "started",
					);
				}
			}
			// Claude runs a turn of its own inside an open turn when a background
			// task's report or a wakeup comes before the turn's prompt: its
			// result names none of the turn's prompts while one still waits.
			// Claude answers that prompt in a later turn, so the turn stays open
			// for it. A prompt that reaches Claude while a tool boundary is still
			// ahead is folded in, and the result that names it answers the turn.
			let earlierAnswer = {};
			if (
				message.type === "result" &&
				activeTurn &&
				!activeTurn.prompts.answeredBy(message.user_message_uuid)
			) {
				earlierAnswer = awaitLaterAnswer(activeTurn, resultFailed(message));
			} else if (message.type === "result" && activeTurn) {
				const turn = activeTurn;
				// A turn Claude began by itself also ends at a result that names
				// a command of its own, such as the wakeup that started it.
				if (
					!turn.own &&
					message.user_message_uuid !== undefined &&
					!turn.prompts.has(message.user_message_uuid)
				) {
					throw adapterError("result_message_identity_mismatch");
				}
				// Claude takes prompts up in order, and only its own turns run
				// ahead of them: any other result comes after the turn's prompt.
				turn.prompts.settle(turn.sdkUserMessageId, "started");
				// A result can name a steer before its command_lifecycle arrives.
				// That answer releases its own hold, never a later prompt's.
				turn.prompts.settle(message.user_message_uuid, "started");
				const summary = resultSummary(
					message,
					turn.sdkUserMessageId,
					turn,
					usageLimitPrefixes,
				);
				// Pinned partial streams are complete; result.result fills only an absent final text block.
				if (!summary.isError && turn.finalAssistantTextBlock?.textObserved !== true) {
					const assistantText = streamText(
						message.result,
						"result_text_invalid",
						MAX_CANONICAL_STREAM_TEXT_BYTES,
					);
					// The pinned SDK makes result.result authoritative when the final stream is absent.
					const providerMessageId = `result-${
						message.user_message_uuid ?? turn.sdkUserMessageId ?? turn.clientMessageId
					}`;
					if (assistantText.length > 0) {
						emitFragments("assistant_delta", assistantText, {
							blockIndex: 0,
							parentToolUseId: null,
							providerMessageId,
						});
						emit("assistant_message_completed", {
							blockCount: 1,
							parentToolUseId: null,
							providerMessageId,
							providerSessionId,
						});
					}
				}
				if (turn.prompts.someWaiting()) {
					// A steer that reached Claude after the turn's last tool
					// boundary is answered in a turn Claude runs right after this
					// result. It was sent into this turn, so the turn stays open
					// for that answer and this result is provider evidence.
					emit("provider_event", {
						...awaitLaterAnswer(turn, summary.isError),
						subtype: summary.subtype,
						type: "result",
					});
					return;
				}
				setCompacting(false);
				activeTurn = undefined;
				if (reportedTask !== undefined) holdReportedTask();
				const usage = contextUsage(turn.lastRequest, message.modelUsage);
				if (usage && fitsSharedClaudeSdkHostEvent("context_usage", usage)) {
					try {
						emit("context_usage", usage);
					} catch {
						// Advisory evidence must never prevent turn completion.
					}
				}
				emit("provider_turn_result", summary);
				if (summary.isError) {
					turn.reject(
						Object.assign(
							adapterError("turn_failed"),
							turnFailure(message, turn, usageLimitPrefixes),
						),
					);
				} else {
					turn.resolve(summary);
				}
				return;
			}
			emit("provider_event", {
				...earlierAnswer,
				subtype:
					message.subtype === undefined
						? null
						: boundedString(message.subtype, "message_subtype_invalid"),
				type: message.type,
			});
		};

		const hostAbort = () => abortController.abort(signal.reason);
		signal.addEventListener("abort", hostAbort, { once: true });
		if (signal.aborted) hostAbort();

		const skipsPermissions = binding.permissionMode === "skip_permissions";
		// auto_edit keeps the interactive approval channel: edits auto-accept
		// (acceptEdits) while commands still ask through canUseTool. Plan mode
		// keeps it too: leaving the plan (ExitPlanMode) is a pending request.
		const sdkPermissionMode =
			binding.permissionMode === "auto_edit"
				? "acceptEdits"
				: binding.permissionMode === "plan"
					? "plan"
					: "default";
		const settings = sessionSettings(binding);
		const options = {
			abortController,
			...(skipsPermissions
				? {
						allowDangerouslySkipPermissions: true,
						permissionMode: "bypassPermissions",
					}
				: {
						canUseTool: interactions.canUseTool,
						permissionMode: sdkPermissionMode,
					}),
			cwd: binding.cwd,
			env: environment,
			...(binding.effort
				? { effort: binding.effort === "ultracode" ? "xhigh" : binding.effort }
				: {}),
			forwardSubagentText: false,
			includeHookEvents: false,
			includePartialMessages: true,
			...(binding.model ? { model: binding.model } : {}),
			pathToClaudeCodeExecutable: runtime.executablePath,
			persistSession: true,
			...(binding.providerSessionId === null
				? {}
				: { resume: binding.providerSessionId }),
			settingSources: ["user", "project", "local"],
			// Settings go to Claude over stdin, not on its command line, where
			// anyone on the machine can read them. The runtime is always the
			// SDK's own Claude Code, which reads them there.
			...(settings
				? {
						settings,
						settingsDelivery: "initialize",
					}
				: {}),
			spawnClaudeCodeProcess,
			systemPrompt: {
				preset: "claude_code",
				type: "preset",
				...(binding.instructions ? { append: binding.instructions } : {}),
			},
		};
		try {
			warmQuery = await startup({
				initializeTimeoutMs: initializationTimeoutMs,
				options,
			});
			if (
				!warmQuery ||
				typeof warmQuery !== "object" ||
				typeof warmQuery.query !== "function" ||
				typeof warmQuery.close !== "function"
			) {
				throw adapterError("warm_query_invalid");
			}
			sdkQuery = warmQuery.query(input);
			if (
				!sdkQuery ||
				typeof sdkQuery !== "object" ||
				typeof sdkQuery[Symbol.asyncIterator] !== "function" ||
				typeof sdkQuery.close !== "function" ||
				typeof sdkQuery.interrupt !== "function"
			) {
				throw adapterError("query_invalid");
			}
		} catch (error) {
			signal.removeEventListener("abort", hostAbort);
			abortController.abort(error);
			if (!sdkQuery && typeof warmQuery?.close === "function") {
				try {
					warmQuery.close();
				} catch {
					// Preserve the startup or Query construction failure.
				}
			}
			if (spawnedProcess && !terminalDelivered) {
				try {
					spawnedProcess.kill("SIGTERM");
				} catch {
					// Preserve the Query construction failure.
				}
			}
			throw error;
		}

		// The driver ends the session on a stream it cannot follow. Leaving
		// the stream loop closes Claude's input, and Claude may exit before
		// the loop has unwound, so the timeline and the relay learn the
		// reason first, inside the loop.
		const failStream = (error) => {
			rejectActiveTurn(adapterError("stream_failed"));
			const reason = `sdk_stream_failed:${errorReason(error)}`;
			recordHostFailure(reason);
			if (!terminalDelivered) deliverTerminal({ reason });
			abortController.abort(error);
			try {
				sdkQuery.close();
			} catch {
				// The typed stream failure remains authoritative.
			}
		};
		const pump = (async () => {
			try {
				for await (const message of sdkQuery) {
					if (terminalDelivered) break;
					try {
						if (!activeTurn && promptSent && !closing && mainThreadWork(message)) {
							await openOwnTurn();
							if (terminalDelivered) break;
						}
						handleMessage(message);
					} catch (error) {
						failStream(error);
						return;
					}
				}
				if (!closing && !terminalDelivered) {
					throw adapterError(initialized ? "stream_ended" : "initialize_stream_ended");
				}
			} catch (error) {
				failStream(error);
			}
		})();

		// A close is planned; an invalidation ends the session on the host's
		// failure, which the relay records before Claude's input closes.
		const stop = (failure) => {
			if (stopPromise) return stopPromise;
			if (failure !== undefined) recordHostFailure(failure);
			stopPromise = (async () => {
				closing = failure ?? "planned";
				interactions.cancelAll("query_close", { emitEvents: !signal.aborted });
				input.close();
				abortController.abort("query_close");
				try {
					sdkQuery.close();
				} catch (error) {
					if (!terminalDelivered) throw error;
				}
				await withTimeout(exited.promise, closeTimeoutMs, "close_timeout");
				await pump;
				return exited.promise;
			})().finally(() => signal.removeEventListener("abort", hostAbort));
			return stopPromise;
		};

		return Object.freeze({
			answerInteraction: interactions.answerInteraction,
			close: () => stop(),
			async interruptTurn({ clientMessageId, interruptRequestId }) {
				if (closing || terminalDelivered) throw adapterError("query_closed");
				boundedString(clientMessageId, "client_message_id_invalid");
				if (
					typeof interruptRequestId !== "string" ||
					!SAFE_OPERATION_TOKEN.test(interruptRequestId)
				) {
					throw adapterError("interrupt_request_id_invalid");
				}
				const turn = activeTurn;
				if (!turn || turn.clientMessageId !== clientMessageId) {
					throw adapterError("stale_turn_identity");
				}
				if (!turn.interruptPromise) {
					setCompacting(false);
					turn.interruptPromise = (async () => {
						// Dispatch in the same JS turn as the identity check. The host
						// owns successor admission until this control request settles.
						const sdkReceipt = interruptReceipt(await sdkQuery.interrupt());
						if (closing || terminalDelivered) throw adapterError("query_closed");
						// The prompts Claude dropped, by the ids they were sent under,
						// so the backend can send again what Dure itself sent (#1795).
						const receipt = Object.freeze({
							...sdkReceipt,
							cancelledClientMessageIds: turn.prompts.clientMessageIds(
								sdkReceipt.cancelledMessageIds,
							),
						});
						emit("provider_turn_interrupt_acknowledged", {
							clientMessageId,
							interruptRequestId,
							...receipt,
						});
						return receipt;
					})();
				}
				return turn.interruptPromise;
			},
			compactingSinceMs: () => activeTurn?.compactingSinceMs,
			backgroundTaskCount: () =>
				reportedTask === undefined ? backgroundTaskCount : Math.max(backgroundTaskCount, 1),
			invalidate: (reason) => stop(reason),
			pendingInteractionCount: interactions.pendingInteractionCount,
			pendingInteractions: interactions.pendingInteractions,
			steerTurn({ clientMessageId, input: steerInput }) {
				if (closing || terminalDelivered) throw adapterError("query_closed");
				if (!activeTurn) throw adapterError("turn_not_running");
				boundedString(clientMessageId, "client_message_id_invalid");
				if (typeof steerInput !== "string") throw adapterError("turn_input_invalid");
				// The CLI reads the same streaming input the turns ride; a user
				// message pushed mid-turn is queued by the provider itself and
				// applied at its next tool boundary. With none left, Claude
				// answers it in a turn of its own after the turn's result.
				const sdkUserMessageId = sdkPromptUuid(binding.identity, clientMessageId);
				pushPrompt(sdkUserMessageId, steerInput);
				activeTurn.prompts.add(sdkUserMessageId, clientMessageId);
				noteCompactCommand(activeTurn, clientMessageId, steerInput);
				emitUserMessage(clientMessageId, sdkUserMessageId);
			},
			startTurn({ clientMessageId, input: turnInput }) {
				if (closing || terminalDelivered) throw adapterError("query_closed");
				// A prompt can reach Claude in the moment it began a turn by
				// itself, before the backend recorded that turn. The backend
				// started the prompt's turn then, so the running turn goes on as
				// the prompt's and ends as a host turn does.
				const joined = activeTurn?.own ? activeTurn : undefined;
				if (activeTurn && !joined) throw adapterError("turn_overlap");
				boundedString(clientMessageId, "client_message_id_invalid");
				if (typeof turnInput !== "string") throw adapterError("turn_input_invalid");
				const sdkUserMessageId = sdkPromptUuid(binding.identity, clientMessageId);
				sendOwedTurnSettings();
				pushPrompt(sdkUserMessageId, turnInput);
				const turn = joined ?? createTurn({ clientMessageId, own: false, sdkUserMessageId });
				settleReportedTask();
				if (joined) Object.assign(joined, { clientMessageId, own: false, sdkUserMessageId });
				turn.prompts.add(sdkUserMessageId, clientMessageId);
				noteCompactCommand(turn, clientMessageId, turnInput);
				activeTurn = turn;
				promptSent = true;
				emitUserMessage(clientMessageId, sdkUserMessageId);
				return turn.promise;
			},
			// A pick of the model or effort reaches the running session through
			// its settings (#3902): the model from Claude's next call to it, the
			// effort from its next turn at the latest. A key no pick has named
			// is never sent, since a cleared key is Claude's own default and
			// not what this Query started with. The pick is what this Query is
			// to run from here on, also when the session does not answer for it.
			async takeTurnSettings({ effort, model }) {
				if (closing || terminalDelivered) throw adapterError("query_closed");
				if (typeof sdkQuery?.applyFlagSettings !== "function") {
					throw adapterError("turn_settings_unsupported");
				}
				const settings = {};
				if (model !== null && model !== turnModel) settings.model = model;
				if (effort !== null && effort !== turnEffort) {
					// ultracode is xhigh with the standing orchestration mode on.
					settings.effortLevel = effort === "ultracode" ? "xhigh" : effort;
					if (effort === "ultracode" || turnEffort === "ultracode") {
						settings.ultracode = effort === "ultracode";
					}
				}
				turnModel = model ?? turnModel;
				turnEffort = effort ?? turnEffort;
				Object.assign(toldTurnSettings, settings);
				if (turnSettingsOwed) {
					await sendTurnSettings({ ...toldTurnSettings });
				} else if (Object.keys(settings).length > 0) {
					await sendTurnSettings(settings);
				}
			},
			takesTurnSettings: () =>
				!closing && !terminalDelivered && typeof sdkQuery?.applyFlagSettings === "function",
		});
	};
}
