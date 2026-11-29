import "../src/styles.css";
import type { AgentRuntimeState } from "../src/agentRuntimeState";
import { createChatView } from "../src/chatView";
import type { AttachedSession, ConversationEntry, HubProbeSession } from "../src/ipc";
import { renderSessionScreen } from "../src/sessionScreen";

// The Chat tab of a Claude Code agent mid-turn, on a computer that takes a
// prompt during a turn. `?messages=none|few|many` picks the conversation;
// `?turn=working|sent|held` is what the person has done: nothing yet, sent
// one message during the turn, or sent a second one behind it. `&offered=0`
// is a computer that does not take a prompt during a turn (older ones).
const query = new URLSearchParams(location.search);
localStorage.clear();

const few: ConversationEntry[] = [
	{ role: "user", text: "Fix the flaky retry test in the sync module." },
	{
		role: "agent",
		text: "I'll start by running the test a few times to see how it fails.",
	},
];
const many: ConversationEntry[] = Array.from({ length: 8 }, (_, turn) => [
	{ role: "user" as const, text: `Step ${turn + 1}: check the next failing case.` },
	{
		role: "agent" as const,
		text: "Checked it. The retry waits on a timer the test never advances, so it times out under load.\n\n```\nok 12 · failed 1\n```",
	},
]).flat();
const entries = { none: [], few, many }[query.get("messages") ?? "few"] ?? few;

const cursor = {
	terminal_epoch: "qa-terminal",
	conversation_id: "qa-conversation",
	turn_completed_count: 3,
	turn_open: true,
	runtime_revision: 40,
};
const working: AgentRuntimeState = {
	lifecycle: "running",
	activity: "working",
	attention: "none",
	revision: "40",
	turnCompletedCount: "3",
	programStatus: "working",
};
const session: HubProbeSession = {
	session_id: "qa-chat",
	session_name: "Fix the flaky retry test",
	workspace_id: "qa",
	session_class: "managed",
	lifecycle: "ready",
	provider_id: "claude",
	runner_principal: "qa",
	runner_instance: "i",
	channel_epoch: "e",
	host_instance_id: "h",
	terminal_epoch: "qa-terminal",
	capabilities: [],
	ready: true,
	conversation: true,
	prompt_while_working: query.get("offered") !== "0",
	box_id: "this-laptop",
	box_label: "QA Mac",
};

const chat = createChatView({
	queueKey: "qa-chat",
	terminalEpoch: "qa-terminal",
	fetch: async () => ({
		outcome: "transcript",
		provider: "claude",
		conversation_id: "qa-conversation",
		entries,
		history_complete: true,
		cursor,
	}),
	send: async () => ({ state: "written_to_pty", record_id: "qa-record" }),
	promptWhileWorking: session.prompt_while_working,
	openTerminal: () => {},
	fallBack: () => {},
	storage: localStorage,
});

const root = document.getElementById("chat-qa")!;
root.replaceChildren(
	renderSessionScreen(
		{
			machineLabel: "QA Mac",
			trail: ["Dure", "QA"],
			runtime: working,
			session,
			attached: { role: "controller" } as AttachedSession,
			panel: "none",
			tray: [],
			history: [],
			siblings: [],
			nowMs: Date.now(),
			haptics: false,
			view: "chat",
		},
		{
			back: () => {},
			transcript: () => document.createElement("div"),
			enableInput: () => {},
			press: () => {},
			type: () => {},
			paste: () => {},
			nativeKey: () => {},
			draft: () => "",
			submit: () => {},
			togglePanel: () => {},
			runCommand: () => {},
			openSession: () => {},
			openSourceControl: () => {},
			chat: (container) => chat.mount(container),
			switchView: () => {},
		},
	),
);
document.documentElement.dataset.screen = "session";
chat.observe(working);
chat.setVisible(true);

/** Type into the real composer and press its Send button. */
function send(text: string): void {
	const input = root.querySelector<HTMLTextAreaElement>(".chat__input")!;
	input.value = text;
	input.dispatchEvent(new Event("input"));
	root.querySelector<HTMLButtonElement>(".chat__send")!.click();
}

const turn = query.get("turn") ?? "working";
setTimeout(() => {
	if (turn === "sent" || turn === "held") send("Also run the linter when you're done.");
	setTimeout(() => {
		if (turn === "held") send("And format the files you changed.");
		root.querySelector<HTMLTextAreaElement>(".chat__input")?.blur();
	}, 50);
}, 50);
