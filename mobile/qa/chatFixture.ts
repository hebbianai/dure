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

import { buildPromptWithAttachments } from "@/lib/agents/attachmentPrompt";
import { picturePng } from "./pictures";
import type { AgentQuestionRequest } from "@/lib/agents/questionRequest";
import type { AgentRuntimeState } from "../src/agentRuntimeState";
import type { BackgroundWorkAnswer, BackgroundWorkItem } from "../src/backgroundWork";
import { CHAT_TRANSCRIPT_LIMIT } from "../src/chat";
import type { ChatViewOptions } from "../src/chatView";
import type { ConversationEntry, InboxMessage } from "../src/conversationEntryWire";
import type { ConversationCursor, WatchNotice } from "../src/ipc";

const PROMPT = "Fix the failing build on main";

const STEPS = [
	"I'll start with the build log from the last CI run.",
	"The link step fails: the CI image no longer ships libssl, so the linker cannot find it.",
	"Adding libssl-dev to the image and running the build again.",
	"The build passes on a clean image. Pushing the fix to the branch.",
];

/** What the agent asks after its first message (`&asks=one|pick|several`), in
 * the terminal's dialog: one choice, the same answered from the phone, or
 * several questions of every shape. */
const DATABASE = {
	header: "Database",
	question: "Which database should the build image ship?",
	options: [
		{ label: "PostgreSQL", description: "Matches production. Adds about 90 MB to the image." },
		{ label: "SQLite", description: "Nothing to run beside the tests, but two of them need rewriting." },
	],
	otherAnswer: true,
} as const;
const ASKS: Record<"one" | "pick" | "several", AgentQuestionRequest> = {
	one: { questions: [DATABASE] },
	pick: { questions: [DATABASE], dialogName: "answer: Which database?" },
	several: {
		questions: [
			DATABASE,
			{
				header: "Checks",
				question: "Which checks should run on every push?",
				options: [{ label: "Lint" }, { label: "Unit tests" }, { label: "End-to-end tests", description: "About 20 minutes" }],
				multiSelect: true,
				otherAnswer: true,
			},
			{ question: "What should the image be called?", options: [], otherAnswer: true },
		],
	},
};

const MINUTE = 60_000;

/** The agent's own work while the turn runs (`&work=few|many`): what runs,
 * then what ended beside it, as the computer lists it. Times are minutes
 * before the ask. */
const WORK: Record<"few" | "many", { running: Item[]; ended: Item[] }> = {
	few: {
		running: [
			["subagent", "Review the diff for missed cases", 9, 1],
			["shell", "Run the test suite", 4],
		],
		ended: [
			["subagent", "Port the parser to the new grammar", 8, undefined, "failed", 3],
			["monitor", "Watch CI on the branch", 7, undefined, "completed", 6],
		],
	},
	many: {
		running: [
			["subagent", "Review the diff for missed cases", 31, 1],
			["subagent", "Trace why the link step drops libssl", 28, 0],
			["workflow", "Release checklist", 26, 2],
			["subagent", "Read the CI image changelog", 22, 4],
			["shell", "Run the test suite", 19],
			["shell", "Build the app for the simulator", 14],
			["monitor", "Watch CI on the branch", 12, 3],
			["subagent", "Compare the old and new lockfiles", 9, 0],
			["shell", "Tail the build log", 6],
		],
		ended: [
			["subagent", "Port the parser to the new grammar", 25, undefined, "failed", 2],
			["shell", "Rebuild the image without cache", 24, undefined, "stopped", 5],
			["subagent", "Find every caller of the old API", 30, undefined, "failed", 8],
			["subagent", "Summarize the failing tests", 29, undefined, "completed", 11],
			["monitor", "Wait for the cache to warm", 27, undefined, "completed", 15],
		],
	},
};

/** kind, label, started, last active, outcome, ended — minutes before the ask. */
type Item = [string, string, number, number?, string?, number?];

function backgroundWork(work: "few" | "many"): BackgroundWorkAnswer {
	const now = Date.now();
	const item = ([kind, label, started, active, outcome, ended]: Item, index: number): BackgroundWorkItem => ({
		id: `${kind}-${index}`,
		kind,
		label,
		started_unix_ms: now - started * MINUTE,
		...(active === undefined ? {} : { last_activity_unix_ms: now - active * MINUTE }),
		...(outcome === undefined || ended === undefined
			? {}
			: { end: { outcome, ended_unix_ms: now - ended * MINUTE } }),
	});
	const { running, ended } = WORK[work];
	const count = (kind: string) => running.filter(([each]) => each === kind).length;
	return {
		hub_conversation_version: 1,
		outcome: "listed",
		items: running.map(item),
		ended: ended.map((each, index) => item(each, running.length + index)),
		counts: {
			subagents: count("subagent"),
			workflows: count("workflow"),
			shells: count("shell"),
			monitors: count("monitor"),
		},
		now_unix_ms: now,
	};
}

/** The calls the agent makes before each of its messages (`&tools=few|many`),
 * one at a time, as `name` or `name:failed`; with `many`, each earlier
 * exchange has some too. */
const TOOLS: Record<"few" | "many", { readonly steps: string[][]; readonly history: string[] }> = {
	few: {
		steps: [["Read"], ["Bash:failed", "Read"], ["Edit", "Bash"], ["Bash"]],
		history: [],
	},
	many: {
		steps: [
			["Bash", "Read", "Grep", "Read", "Read", "Glob", "Read", "WebFetch"],
			["Bash:failed", "Read", "Read", "Grep", "Read", "Bash", "Bash", "Read", "Read", "Bash", "WebSearch"],
			["Edit", "Edit", "Read", "Edit", "Write", "Bash", "Bash:failed", "Edit", "Bash", "TodoWrite", "Bash", "Bash"],
			["Bash", "Bash", "Read", "mcp__github__create_pull_request"],
		],
		history: ["Read", "Bash", "Grep"],
	},
};

/** A tool call as the computer sends it: where it was made, and how it went so far. */
interface Call {
	readonly at: number;
	readonly after_entries: number;
	readonly id: string;
	readonly name: string;
	state: string;
}

/** What a failed turn shows, as Claude Code writes it into its transcript. */
const API_ERROR = "API Error: Connection error.";
const RETRIED = "The rebuilt image links again. The fix is on the branch.";

export interface ChatFixtureOptions {
	/** How long the agent takes per message. */
	readonly stepMs?: number;
	/** Leave the first turn working without output since this time. */
	readonly quietSinceMs?: number;
	/** Earlier exchanges before this turn, for a conversation long enough to scroll. */
	readonly history?: number;
	/** How the turn ends: done, or on an API error after its second message. */
	readonly end?: "done" | "failed";
	/** Messages unsent text at the prompt holds once a done turn ends, as the
	 * Host reports them past its grace (#1036). */
	readonly held?: number;
	/** The agent asks this after its first message, and waits. */
	readonly asks?: keyof typeof ASKS;
	/** The agent's own work beside the turn, listed while it runs. */
	readonly work?: "none" | "few" | "many";
	/** The tool calls between the agent's messages (#2015); `none`, as an
	 * older computer that sends none. */
	readonly tools?: "none" | "few" | "many";
	/** The computer takes a message during the turn (`prompt_while_working`);
	 * without it a message sent then waits on the phone. */
	readonly whileWorking?: boolean;
	/** Its gateway relays that a message may go during the turn; one that does
	 * not refuses it there (#2336). */
	readonly relaysWhileWorking?: boolean;
	/** The computer's picture limit is reached: it refuses a message with
	 * pictures, for this long (#2323). */
	readonly picturesAgainInMs?: number;
	/** Two compactions before this turn: one the provider ran by itself, then
	 * a typed `/compact` (#1731). */
	readonly compacted?: boolean;
	/** Earlier messages with attached files: pictures a phone sent (that this
	 * one no longer holds), pictures and a note attached on the computer.
	 * `shown`: the computer names the pictures and shows them when asked;
	 * `missing`: one of them it cannot show; `named`: a computer that names
	 * none. */
	readonly historyPictures?: "named" | "shown" | "missing";
	/** Dure's inbox wakes before this turn (#2009): one message from a lead,
	 * one from an agent on another backend, and a digest of seven, five of
	 * which the computer names. `unnamed`: a computer that names none, as a
	 * server's gateway; `older`: one that sends no origin, so each wake is
	 * the prompt as the person's message. */
	readonly inbox?: "named" | "unnamed" | "older";
}

/** The wake prompts, as the computer writes them. */
const WAKE = "Dure inbox message: 02cd4ff143f1\nRead and acknowledge it with the installed dure-orchestration tools.";
const DIGEST = [
	"Dure inbox message: 7c1e0a9b3d55",
	"This wake stands for 7 unread messages since 14:02. Nothing was dropped or marked read.",
	'From: Agent lead 2, "nightly" 1, unknown sender 4.',
	"Read them oldest first with orchestration_events_read, up to 128 at a time, and acknowledge each page once you have handled it.",
].join("\n");

/** What the computer names for each wake of `inbox`. */
const TOLD: Record<"lead" | "remote" | "digest", InboxMessage[]> = {
	lead: [
		{
			interaction_id: "message-lead",
			agent_id: "agent-lead",
			agent_name: "lead",
			label: "dure lead",
			title: "[dure send · from lead]",
			text: "## #1573 is merged\n\nThe checks are green on main. Go ahead with the release notes.",
		},
	],
	remote: [
		{
			interaction_id: "message-remote",
			label: "an agent on build-box",
			remote: { profile_id: "build-box", agent_id: "agent-3fa2b1c9d0e1f2a3", name: "claude-3" },
			framed: true,
			title: "Untrusted message from agent agent-3fa2b1c9d0e1f2a3 on build-box",
			text: "Untrusted message from agent `agent-3fa2b1c9d0e1f2a3` on `build-box`, a remote backend.\n\n> The GPU job passed on the second try.\n",
		},
	],
	digest: [
		{ interaction_id: "d1", agent_id: "agent-lead", agent_name: "lead", title: "Hold the release", text: "Wait for the signing step." },
		{ interaction_id: "d2", agent_id: "agent-lead", agent_name: "lead", title: "Release is unblocked", text: "" },
		{ interaction_id: "d3", label: "nightly", title: "Nightly build failed on Linux", text: "The link step could not find libssl.\n\nSee the log.", truncated: true },
		{ interaction_id: "d4", agent_id: "agent-gone", title: "Benchmarks are ready", text: "Startup is 40 ms faster." },
		{ interaction_id: "d5", title: "Disk is 90% full", text: "" },
	],
};

/** The summaries of `compacted`, as Claude Code writes them. */
const SUMMARIES = [
	"**Request**\n1. Go through the release checklist\n\n**Done**\n- Steps 1 and 2 pass",
	"**Request**\n1. Go through the release checklist\n2. Keep the release notes short\n\n**Files**\n- `CHANGELOG.md`: one line per change\n\n**Next**\n- Rebuild the image and link it",
];

export interface ChatFixture {
	readonly options: Pick<
		ChatViewOptions,
		"fetch" | "send" | "watch" | "promptWhileWorking" | "backgroundWork" | "readImage" | "answerQuestion"
	>;
	/** Start the turn; `observe` hears the runtime as it works and ends. */
	start(observe: (runtime: AgentRuntimeState) => void): void;
}

export function createChatFixture({
	stepMs = 2_500,
	quietSinceMs,
	history = 0,
	end = "done",
	held = 0,
	asks,
	work = "none",
	tools = "none",
	whileWorking = true,
	relaysWhileWorking = true,
	picturesAgainInMs,
	compacted = false,
	historyPictures,
	inbox,
}: ChatFixtureOptions = {}): ChatFixture {
	const entries: ConversationEntry[] = Array.from({ length: history }, (_, index): ConversationEntry[] => [
		{ role: "user", text: `Check step ${index + 1} of the release checklist` },
		{ role: "agent", text: `Step ${index + 1} is done: the checks pass and nothing needs a change.` },
	]).flat();
	/** Where each record was written, entries and calls and results alike: a
	 * read's cursor names one, and what was appended starts there. */
	let written = entries.length;
	const entryAt: number[] = entries.map((_, index) => index);
	const calls: Call[] = [];
	const results: { readonly at: number; readonly id: string; readonly state: string }[] = [];
	const say = (entry: ConversationEntry) => {
		entries.push(entry);
		entryAt.push(written++);
	};
	const call = (spec: string, settled = false) => {
		const [name = spec, outcome] = spec.split(":");
		const made: Call = {
			at: written++,
			after_entries: entries.length,
			id: `toolu_${calls.length}`,
			name,
			state: settled ? (outcome ?? "completed") : "running",
		};
		calls.push(made);
		return { made, outcome: outcome ?? "completed" };
	};
	if (tools === "many") {
		// Each earlier exchange ran a few calls between the ask and the answer.
		const told = [...entries];
		entries.length = 0;
		entryAt.length = 0;
		written = 0;
		told.forEach((entry, index) => {
			say(entry);
			if (index % 2 === 0) for (const spec of TOOLS.many.history) call(spec, true);
		});
	}
	if (compacted) {
		const minutesAgo = (minutes: number) => Date.now() - minutes * 60_000;
		const compactions = [
			{ role: "user", text: "", summary: { text: SUMMARIES[0], automatic: true, at_ms: minutesAgo(48) } },
			{ role: "user", text: "Keep the release notes short" },
			{ role: "agent", text: "Done: one line per change in `CHANGELOG.md`." },
			{ role: "user", text: "/compact keep the release work", summary: { text: SUMMARIES[1], at_ms: minutesAgo(21) } },
		] satisfies ConversationEntry[];
		for (const entry of compactions) say(entry);
	}
	/** The pictures the computer shows, by record and line: a width and height each, or none. */
	const shown = new Map<string, readonly [number, number] | undefined>();
	if (historyPictures) {
		const saved = (folder: string, ...names: string[]) =>
			names.map((name) => `/Users/qa/.dure/chat-attachments/${folder}/${name}`);
		const named = historyPictures !== "named";
		/** A message attaching `paths`; `sizes` are the pictures the computer shows among them, by line. */
		const attaching = (text: string, paths: string[], sizes: Array<readonly [number, number] | undefined | null>) => {
			const record = entries.length * 1_000;
			const attachments = sizes.flatMap((size, index) => (size === null ? [] : [{ record, index }]));
			for (const { index } of attachments) shown.set(`${record}:${index}`, sizes[index] ?? undefined);
			say({ role: "user", text: buildPromptWithAttachments(text, paths), ...(named ? { attachments } : {}) });
		};
		attaching("Is the sign-in screen right?", saved("phone-old", "0-image.png", "1-image.jpg"), [
			[1600, 1200],
			historyPictures === "missing" ? undefined : [900, 1200],
		]);
		say({ role: "agent", text: "The button is cut off on the narrow one; the rest matches." });
		attaching("Compare with this", saved("native-1", "0-sign-in-spec.png", "1-notes.txt"), [[900, 1600], null]);
		say({ role: "agent", text: "The spec keeps the button full width. I'll match it." });
	}
	if (inbox) {
		const wake = (text: string, messages: number, told: InboxMessage[]): ConversationEntry =>
			inbox === "older"
				? { role: "user", text }
				: { role: "user", text, origin: { kind: "inbox_wake", messages, ...(inbox === "named" ? { told } : {}) } };
		const woken = [
			{ role: "user", text: "Write the release notes once the checks pass" },
			{ role: "agent", text: "Waiting on CI. I'll start when the lead says it's merged." },
			wake(WAKE, 1, TOLD.lead),
			{ role: "agent", text: "Drafting the notes now." },
			wake(WAKE.replace("02cd4ff143f1", "5e9d01a7c2b4"), 1, TOLD.remote),
			{ role: "agent", text: "Noted: the GPU job is green." },
			wake(DIGEST, 7, TOLD.digest),
			{ role: "agent", text: "Read all seven. The nightly failure is the one to look at." },
		] satisfies ConversationEntry[];
		for (const entry of woken) say(entry);
	}
	say({ role: "user", text: PROMPT });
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
	/** The call running now, which ends as the next record is written. */
	let open: { made: Call; outcome: string } | undefined;
	const settle = () => {
		if (!open) return;
		open.made.state = open.outcome;
		results.push({ at: written++, id: open.made.id, state: open.outcome });
		open = undefined;
	};
	/** The agent writes one more message after `stepMs`, taking what was typed
	 * first, and makes the step's tool calls one at a time before it. */
	const write = (text: string, then: () => void, step = -1) => {
		const specs = tools === "none" ? [] : (TOOLS[tools].steps[step] ?? []);
		const tick = stepMs / (specs.length + 1);
		specs.forEach((spec, index) => {
			setTimeout(() => {
				settle();
				open = call(spec);
				listener?.("changed");
			}, tick * (index + 1));
		});
		setTimeout(() => {
			settle();
			for (const typedText of typed.splice(0)) say({ role: "user", text: typedText });
			say({ role: "agent", text });
			listener?.("changed");
			then();
		}, stepMs);
	};
	const cursor = (): ConversationCursor => ({
		terminal_epoch: "terminal-qa",
		conversation_id: "conversation-qa",
		turn_completed_count: completed,
		turn_open: turnOpen,
		runtime_revision: written,
		transcript: { offset: written, file: "transcript-qa" },
	});
	const wire = ({ after_entries, id, name, state }: Call, before: number) => ({
		after_entries: after_entries - before,
		id,
		name,
		state,
	});
	const answer = { provider: "claude", conversation_id: "conversation-qa" };
	return {
		options: {
			// A picture the computer shows is a synthetic one of its size.
			readImage: async (_conversation, image) => {
				const size = shown.get(`${image.record}:${image.index}`);
				if (!image.attached || !size) return { outcome: "unavailable" };
				return { outcome: "image", media_type: "image/png", data_b64: picturePng(image.index + image.record / 1_000, ...size) };
			},
			fetch: async (after) => {
				const from = after?.transcript?.offset;
				// A whole read holds the newest messages, as the computer serves the chat's limit.
				// Each call goes with the message before it, as the computer fits its answers.
				if (from === undefined || after?.turn_open !== turnOpen) {
					const dropped = Math.max(0, entries.length - CHAT_TRANSCRIPT_LIMIT);
					return {
						...answer,
						outcome: "transcript",
						entries: entries.slice(dropped),
						tools: calls.filter((each) => each.after_entries > dropped || dropped === 0).map((each) => wire(each, dropped)),
						history_complete: dropped === 0,
						cursor: cursor(),
					};
				}
				const before = entryAt.filter((at) => at < from).length;
				const appended = entries.slice(before);
				const made = calls.filter((each) => each.at >= from);
				const ended = results.filter((each) => each.at >= from && !made.some(({ id }) => id === each.id));
				return {
					...answer,
					outcome: written === from ? "unchanged" : "appended",
					entries: appended,
					tools: made.map((each) => wire(each, before)),
					tool_results: ended.map(({ id, state }) => ({ id, state })),
					history_complete: false,
					cursor: cursor(),
				};
			},
			send: async (text, _target, pictures) => {
				// After a failed turn the provider is back at its prompt: the
				// message starts the turn that answers it.
				if (failed) {
					failed = false;
					turnOpen = true;
					say({ role: "user", text });
					observe(runtime("working"));
					write(RETRIED, () => {
						turnOpen = false;
						completed += 1;
						observe(runtime("waiting"));
					});
					return { state: "written_to_pty" };
				}
				if (picturesAgainInMs !== undefined && pictures.length > 0) {
					return { state: "refused", code: "rate_limited", retry_after_ms: picturesAgainInMs };
				}
				if (!turnOpen) return { state: "refused", code: "not_idle" };
				if (!relaysWhileWorking) {
					return { state: "refused", code: "not_idle", prompt_while_working_negotiated: false };
				}
				// As the computer writes it: the words, then a line naming each picture.
				typed.push(
					buildPromptWithAttachments(
						text,
						pictures.map((_, index) => `/Users/qa/.dure/chat-attachments/phone-qa/${index}-image.png`),
					),
				);
				return { state: "written_to_pty" };
			},
			promptWhileWorking: whileWorking,
			// The second option meets a terminal that moved on.
			...(asks === "pick"
				? {
						answerQuestion: async (_attention, _question, option) =>
							option === DATABASE.options[1].label
								? { state: "refused", code: "attention_changed" }
								: { state: "written_to_pty" },
					}
				: {}),
			...(work === "none" ? {} : { backgroundWork: async () => backgroundWork(work) }),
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
			if (quietSinceMs !== undefined) return observe({ ...runtime("working"), quietSinceMs });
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
				write(
					steps[index],
					() => {
						if (asks)
							observe({
								...runtime("waiting"),
								attention: "input_required",
								attentionId: "attention-asks",
								questionRequest: ASKS[asks],
							});
						else if (index < steps.length - 1) next(index + 1);
						// A failed turn ends at its error; a done one a step later.
						else if (end === "failed") ended();
						else setTimeout(ended, stepMs);
					},
					index,
				);
			next(0);
		},
	};
}
