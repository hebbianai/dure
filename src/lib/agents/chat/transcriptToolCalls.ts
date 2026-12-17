/** The tool calls a provider transcript holds between its messages, as
 * consecutive reads of it carry them: each read checked at the boundary,
 * then joined as one read holds them. Every view of a terminal agent's
 * conversation shows them from here — the desktop's (`nativeAgentChat.ts`,
 * `nativeTranscriptFollow.ts`) and the phone's Chat (`mobile/src/chatTools.ts`)
 * — so what a call is and where it goes are decided once. A call's `input` is
 * what its read carried: the desktop's bounded copy, or none on the phone,
 * which never receives it (#2015). */

export type ProviderToolCallState =
	| "running"
	| "completed"
	| "failed"
	| "canceled";

/** One tool call the agent made between the transcript's messages, as the
 * provider's own records hold it. Its output is never read. */
export interface ProviderToolCall {
	/** How many of the transcript's `entries` come before this call. */
	afterEntries: number;
	callId: string;
	/** The provider's tool name (`Bash`, `Read`…), or a Codex item kind
	 * (`commandExecution`, `fileChange`…). */
	name: string;
	state: ProviderToolCallState;
	/** Bounded where the desktop read it; null where none crossed. */
	input: unknown;
}

const TOOL_CALL_STATES: ReadonlySet<string> = new Set<ProviderToolCallState>([
	"running",
	"completed",
	"failed",
	"canceled",
]);
const MAX_TOOL_ID_LENGTH = 256;

function boundedToolText(value: unknown): value is string {
	return (
		typeof value === "string" &&
		value.length > 0 &&
		value.length <= MAX_TOOL_ID_LENGTH
	);
}

/** The tool calls of one transcript read, checked at the boundary: a call
 * that is malformed, repeats an earlier call's id or sits outside the read's
 * messages is left out on its own, so one bad record never costs the
 * conversation. Kept in transcript order. */
export function nativeTranscriptToolCalls(
	tools: unknown,
	entryCount: number,
): ProviderToolCall[] {
	if (!Array.isArray(tools)) return [];
	const calls: ProviderToolCall[] = [];
	const seen = new Set<string>();
	for (const candidate of tools) {
		if (typeof candidate !== "object" || candidate === null) continue;
		const { afterEntries, callId, name, state, input } = candidate as Record<
			string,
			unknown
		>;
		if (
			!Number.isSafeInteger(afterEntries) ||
			(afterEntries as number) < 0 ||
			(afterEntries as number) > entryCount ||
			!boundedToolText(callId) ||
			!boundedToolText(name) ||
			typeof state !== "string" ||
			!TOOL_CALL_STATES.has(state) ||
			seen.has(callId)
		) {
			continue;
		}
		seen.add(callId);
		calls.push({
			afterEntries: afterEntries as number,
			callId,
			name,
			state: state as ProviderToolCallState,
			input: input ?? null,
		});
	}
	return calls.sort((left, right) => left.afterEntries - right.afterEntries);
}

/** How calls an earlier read holds ended, by the results a read after its
 * newer cursor holds, checked at the boundary like its calls: a malformed
 * result is left out on its own, and the newer of two results for one call
 * wins. */
function nativeTranscriptToolResults(
	results: unknown,
): Map<string, ProviderToolCallState> {
	const ended = new Map<string, ProviderToolCallState>();
	if (!Array.isArray(results)) return ended;
	for (const candidate of results) {
		if (typeof candidate !== "object" || candidate === null) continue;
		const { callId, state } = candidate as Record<string, unknown>;
		if (
			boundedToolText(callId) &&
			typeof state === "string" &&
			TOOL_CALL_STATES.has(state)
		) {
			ended.set(callId, state as ProviderToolCallState);
		}
	}
	return ended;
}

/** One read's share of a join: how many messages it holds, its calls and
 * the results it holds for earlier reads' calls (see `results`). */
export interface NativeTranscriptReadCalls {
	readonly entryCount: number;
	readonly tools: unknown;
	readonly results?: unknown;
}

/** The calls of consecutive transcript reads, oldest first, as one read
 * holds them: each read is checked on its own and its calls sit after the
 * messages of the reads before it; a call a later read records again keeps
 * its place and takes the newer state, as the reader does within one read;
 * and a later read's results end the earlier reads' calls. Every join of
 * reads (older pages above the newest read, what was appended below it)
 * goes through here. */
export function joinedTranscriptToolCalls(
	reads: readonly NativeTranscriptReadCalls[],
): ProviderToolCall[] {
	const tools: ProviderToolCall[] = [];
	const position = new Map<string, number>();
	let before = 0;
	for (const read of reads) {
		for (const [callId, state] of nativeTranscriptToolResults(read.results)) {
			const earlier = position.get(callId);
			if (earlier !== undefined) {
				tools[earlier] = { ...(tools[earlier] as ProviderToolCall), state };
			}
		}
		for (const call of nativeTranscriptToolCalls(read.tools, read.entryCount)) {
			const earlier = position.get(call.callId);
			if (earlier === undefined) {
				position.set(call.callId, tools.length);
				tools.push({ ...call, afterEntries: before + call.afterEntries });
			} else {
				tools[earlier] = {
					...(tools[earlier] as ProviderToolCall),
					state: call.state,
					input: call.input,
				};
			}
		}
		before += read.entryCount;
	}
	return tools;
}

/** How a call shows among the messages: one without a recorded result is
 * running only in the newest turn, which starts after `newestTurnStart`
 * entries (just past the person's newest message); in an earlier turn it
 * was cut off. */
export function shownToolCallState(
	call: Pick<ProviderToolCall, "afterEntries" | "state">,
	newestTurnStart: number,
): ProviderToolCallState {
	return call.state === "running" && call.afterEntries < newestTurnStart
		? "canceled"
		: call.state;
}
