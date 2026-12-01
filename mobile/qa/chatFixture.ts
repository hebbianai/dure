/**
 * A computer for the session harness's Chat (`session.html?view=chat`): it
 * streams one working turn the way a paired computer serves a terminal
 * agent's transcript. Each message the agent writes is told on the watch, and
 * the chat's next ask with its cursor is answered with only what was appended.
 * A message sent during the turn is taken at the agent's next step, as a
 * provider reads typed input between steps. With `end: "failed"` the turn
 * ends on an API error after its second message instead, and a message sent
 * then starts the turn that answers it.
 */

import type { AgentRuntimeState } from "../src/agentRuntimeState";
import { CHAT_TRANSCRIPT_LIMIT } from "../src/chat";
import type { ChatViewOptions } from "../src/chatView";
import type { ConversationCursor, ConversationEntry, WatchNotice } from "../src/ipc";

const PROMPT = "Fix the failing build on main";

const STEPS = [
	"I'll start with the build log from the last CI run.",
	"The link step fails: the CI image no longer ships libssl, so the linker cannot find it.",
	"Adding libssl-dev to the image and running the build again.",
	"The build passes on a clean image. Pushing the fix to the branch.",
];

/** What a failed turn shows, as Claude Code writes it into its transcript. */
const API_ERROR = "API Error: Connection error.";
const RETRIED = "The rebuilt image links again. The fix is on the branch.";

export interface ChatFixtureOptions {
	/** How long the agent takes per message. */
	readonly stepMs?: number;
	/** Earlier exchanges before this turn, for a conversation long enough to scroll. */
	readonly history?: number;
	/** How the turn ends: done, or on an API error after its second message. */
	readonly end?: "done" | "failed";
	/** Messages unsent text at the prompt holds once a done turn ends, as the
	 * Host reports them past its grace (#1036). */
	readonly held?: number;
}

export interface ChatFixture {
	readonly options: Pick<ChatViewOptions, "fetch" | "send" | "watch" | "promptWhileWorking">;
	/** Start the turn; `observe` hears the runtime as it works and ends. */
	start(observe: (runtime: AgentRuntimeState) => void): void;
}

export function createChatFixture({
	stepMs = 2_500,
	history = 0,
	end = "done",
	held = 0,
}: ChatFixtureOptions = {}): ChatFixture {
	const entries: ConversationEntry[] = Array.from({ length: history }, (_, index): ConversationEntry[] => [
		{ role: "user", text: `Check step ${index + 1} of the release checklist` },
		{ role: "agent", text: `Step ${index + 1} is done: the checks pass and nothing needs a change.` },
	]).flat();
	entries.push({ role: "user", text: PROMPT });
	let turnOpen = true;
	let completed = 0;
	let failed = false;
	let observe: (runtime: AgentRuntimeState) => void = () => {};
	const runtime = (activity: "working" | "waiting"): AgentRuntimeState => ({
		lifecycle: "running",
		activity,
		attention: failed ? "error" : "none",
		revision: String(entries.length),
		turnCompletedCount: String(completed),
		// The Host's word that the provider takes typed input now.
		programStatus: activity === "working" ? "working" : "idle",
	});
	// Typed during the turn, waiting for the agent's next step.
	const typed: string[] = [];
	let listener: ((notice: WatchNotice) => void) | undefined;
	/** The agent writes one more message after `stepMs`, taking what was typed first. */
	const write = (text: string, then: () => void) =>
		setTimeout(() => {
			for (const typedText of typed.splice(0)) entries.push({ role: "user", text: typedText });
			entries.push({ role: "agent", text });
			listener?.("changed");
			then();
		}, stepMs);
	const cursor = (): ConversationCursor => ({
		terminal_epoch: "terminal-qa",
		conversation_id: "conversation-qa",
		turn_completed_count: completed,
		turn_open: turnOpen,
		runtime_revision: entries.length,
		transcript: { offset: entries.length, file: "transcript-qa" },
	});
	const answer = { provider: "claude", conversation_id: "conversation-qa" };
	return {
		options: {
			fetch: async (after) => {
				const from = after?.transcript?.offset;
				// A whole read holds the newest messages, as the computer serves the chat's limit.
				if (from === undefined || after?.turn_open !== turnOpen) {
					return {
						...answer,
						outcome: "transcript",
						entries: entries.slice(-CHAT_TRANSCRIPT_LIMIT),
						history_complete: entries.length <= CHAT_TRANSCRIPT_LIMIT,
						cursor: cursor(),
					};
				}
				const appended = entries.slice(from);
				return {
					...answer,
					outcome: appended.length === 0 ? "unchanged" : "appended",
					entries: appended,
					history_complete: false,
					cursor: cursor(),
				};
			},
			send: async (text) => {
				// After a failed turn the provider is back at its prompt: the
				// message starts the turn that answers it.
				if (failed) {
					failed = false;
					turnOpen = true;
					entries.push({ role: "user", text });
					observe(runtime("working"));
					write(RETRIED, () => {
						turnOpen = false;
						completed += 1;
						observe(runtime("waiting"));
					});
					return { state: "written_to_pty" };
				}
				if (!turnOpen) return { state: "refused", code: "not_idle" };
				typed.push(text);
				return { state: "written_to_pty" };
			},
			promptWhileWorking: true,
			watch: async (onNotice) => {
				listener = onNotice;
				queueMicrotask(() => onNotice("changed"));
				return () => {
					if (listener === onNotice) listener = undefined;
				};
			},
		},
		start(observed) {
			observe = observed;
			observe(runtime("working"));
			const steps = end === "failed" ? [...STEPS.slice(0, 2), API_ERROR] : STEPS;
			const ended = () => {
				turnOpen = false;
				failed = end === "failed";
				// A failed turn completes nothing.
				completed = failed ? 0 : 1;
				observe(
					held > 0 && !failed
						? {
								...runtime("waiting"),
								attention: "input_required",
								attentionId: "attention-held",
								inputReason: "held_prompts",
								heldPrompts: { count: held },
							}
						: runtime("waiting"),
				);
			};
			const next = (index: number) =>
				write(steps[index], () => {
					if (index < steps.length - 1) next(index + 1);
					// A failed turn ends at its error; a done one a step later.
					else if (end === "failed") ended();
					else setTimeout(ended, stepMs);
				});
			next(0);
		},
	};
}
