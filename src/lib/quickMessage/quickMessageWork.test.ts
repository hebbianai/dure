// @vitest-environment jsdom
// The quick message box's recipients as the main window reads them from the
// app's stores (#3098): the rows Work shows, told apart by their row, never
// by an agent's id alone (#3259).
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { DirectConversation } from "@/lib/team/direct/directConversations";

const direct = vi.hoisted(() => ({
	rows: [] as DirectConversation[],
	sources: [
		{ profile: "local", state: "ready" },
		{ profile: "build", server: "Build server", state: "ready" },
	],
}));

vi.mock("@/lib/team/direct/appDirectConversations", () => {
	let state = { rows: direct.rows, sources: direct.sources };
	return {
		directConversations: () => ({
			getState: () => {
				if (state.rows !== direct.rows) state = { rows: direct.rows, sources: direct.sources };
				return state;
			},
			subscribe: () => () => undefined,
			workspaceOf: (profile: string) => ({ organization: `org-${profile}` }),
		}),
		watchDirectConversations: () => () => undefined,
	};
});

/** What bringing an agent's pane forward did, in order. */
const forward = vi.hoisted(() => ({ did: [] as string[], revealed: true }));
vi.mock("@/lib/workspace/window/bringWindowForward", () => ({
	bringWindowForward: async () => void forward.did.push("window forward"),
}));
vi.mock("@/lib/agents/nextUpNavigation", async (original) => ({
	...(await original<object>()),
	revealAgent: (agentId: string) => {
		forward.did.push(`pane of ${agentId}`);
		return forward.revealed;
	},
}));

import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentPinKey } from "@/lib/agents/agentPin";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { agentTitle } from "@/lib/agents/agentTitle";
import { publishConversationPlace } from "@/lib/agents/chat/conversationPresentationState";
import { nativeAgentChatDraftIdentity } from "@/lib/agents/chat/nativeAgentChat";
import { t } from "@/lib/i18n";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import { useQuickPrompt } from "@/lib/quickMessage/quickMessagePrompt";
import { followQuickTargets, openAgentPane, readQuickTargets } from "@/lib/quickMessage/quickMessageWork";
import { draftPlace } from "@/lib/team/composerDrafts";
import { conversationKey } from "@/lib/team/teamModel";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { useStore } from "@/store";
import { agentFixture, managedAgentFixture, managedBindingFixture, stopFenceFixture } from "@/test/agentFixtures";
import type { Agent, Project } from "@/types";

/** The agent `id` as the backend `profile` runs it. */
function agent(id: string, profile: string): Agent {
	return agentFixture({
		id,
		name: id,
		provider: "claude",
		sessionId: `session-${id}-${profile}`,
		runtimeBinding: { runtime: "hmux_managed_v1", source: profile === "local" ? "local" : "ssh", backendProfileId: profile },
	} as Partial<Agent>);
}

/** The person's conversation with `lead` on the backend `profile`. */
function conversation(profile: string): DirectConversation {
	return {
		conversation: `dm-lead-${profile}`,
		kind: "dm",
		with: [
			{ principal: "p-person", kind: "person" },
			{ principal: `p-lead-${profile}`, kind: "agent", agentId: "lead", name: "lead" },
		],
		newest: { seq: 1, atMs: profile === "local" ? 2_000 : 1_000, author: `p-lead-${profile}`, text: "", files: 0 },
		unread: 0,
		lastReadSeq: 1,
		key: `${profile} dm-lead`,
		source: profile === "local" ? { profile } : { profile, server: "Build server" },
		notSent: false,
	};
}

/** A local terminal agent the person has no conversation with, whose
 * provider's conversation is recorded for the terminal generation
 * `epoch-1`: Work shows its own work. */
const codex = managedAgentFixture({
	id: "codex",
	name: "codex",
	provider: "codex",
	sessionId: "session-codex",
	runtimeBinding: managedBindingFixture({
		sessionId: "session-codex",
		conversationIdentity: {
			...stopFenceFixture({ terminalEpoch: "epoch-1" }),
			schemaVersion: 1,
			sessionId: "session-codex",
			workspaceId: "workspace-1",
			revision: "1",
			observedThroughOutputSeq: "1",
			source: "provider_event",
			providerId: "codex",
			conversationId: "conversation-1",
		},
	}),
});
const running: HmuxAgentRuntimeState = {
	terminalEpoch: "epoch-1",
	revision: "1",
	observedThroughOutputSeq: "1",
	source: "provider_event",
	lifecycle: "running",
	activity: "waiting",
	attention: "none",
	turnCompletedCount: "3",
};
/** Codex as the app's watcher shows it and as its Host reports it; `null`
 * for a Host that reports nothing of it. */
function codexIs(state: AgentDisplayState, runtime: HmuxAgentRuntimeState | null = running) {
	useAgentAttention.setState({ displayStates: { codex: state } });
	useStore.setState({ sessionAgentRuntimeState: runtime ? { [codex.sessionId]: runtime } : {} });
}
const codexTarget = () => readQuickTargets().find((each) => each.agentId === "codex");

const initialAgents = useStore.getState().agents;

beforeEach(() => {
	useStore.setState({ agents: [agent("lead", "local"), agent("lead", "build")] });
	direct.rows = [conversation("local"), conversation("build")];
});

afterEach(() => {
	useStore.setState({ agents: initialAgents, sessionAgentRuntimeState: {}, chatDraftMoves: {} });
	useAgentAttention.setState({ displayStates: {} });
	useQuickPrompt.setState(useQuickPrompt.getInitialState(), true);
	useWorkListChoices.setState(useWorkListChoices.getInitialState(), true);
	useFailedStarts.setState(useFailedStarts.getInitialState(), true);
	direct.rows = [];
});

describe("the quick message box's recipients (#3098)", () => {
	it("keeps a waiting child's server before it has a conversation", () => {
		for (const profile of ["local", "build"]) {
			useFailedStarts.getState().keep(`${profile}\nchild`, undefined, {
				agentId: "child", name: "Review", unlisted: { profile, sinceMs: 1 },
			});
		}
		expect(readQuickTargets().find(({ recipient }) => recipient.id === "build\nchild")).toMatchObject({
			profile: "build", recipient: { detail: "Build server" },
		});
	});

	it("are two for two agents of one id on two backends, each with its name, its draft and its way to send", () => {
		const leads = readQuickTargets().filter((each) => each.agentId === "lead");
		const [app] = useStore.getState().agents;
		expect(leads.map(({ recipient, profile, conversation, place }) => ({ recipient, profile, conversation, place }))).toEqual(
			["local", "build"].map((profile) => ({
				recipient: {
					id: `${profile}\nlead`,
					name: agentTitle(app as Agent, useStore.getState()),
					detail: profile === "local" ? t("common.backend.thisComputer") : "Build server",
					provider: "claude",
					waits: false,
					kind: "message",
					files: false,
				},
				profile,
				conversation: { organization: `org-${profile}`, conversation: `dm-lead-${profile}` },
				place: draftPlace(conversationKey(`org-${profile}`, `dm-lead-${profile}`)),
			})),
		);
	});

	it("leave out an agent the person hid in Work", () => {
		useStore.setState({ agents: [...useStore.getState().agents, agent("ray", "local")] });
		expect(readQuickTargets().map((each) => each.recipient.id)).toContain("local\nray");
		useWorkListChoices.setState({ hidden: { "local\nray": "no-message" } });
		expect(readQuickTargets().map((each) => each.recipient.id)).toEqual(["local\nlead", "build\nlead"]);
	});

	it("write to an agent's own work through its composer while Work shows one, also while that composer takes no prompt", () => {
		useStore.setState({ agents: [codex] });
		codexIs("waiting");
		expect(codexTarget()).toMatchObject({
			recipient: { id: "local\ncodex", kind: "prompt", files: true },
			prompt: { agentId: "codex", sessionId: "session-codex", draft: nativeAgentChatDraftIdentity(codex), files: true },
		});
		expect(codexTarget()?.place).toBeUndefined();
		// Working, waiting on an approval, a turn that failed: Send is off for
		// now, and the agent stays the same recipient.
		for (const state of ["working", "blocked", "input", "error"] as const) {
			codexIs(state, { ...running, activity: state === "working" ? "working" : "waiting" });
			expect(codexTarget()?.recipient.kind).toBe("prompt");
		}
	});

	it("open in Dure an agent whose own work Work shows without its composer", () => {
		useStore.setState({ agents: [codex] });
		const kind = () => codexTarget()?.recipient.kind;
		// Signed out: the composer's place says so instead.
		codexIs("signedOut");
		expect(kind()).toBe("opensInDure");
		// Its Host reports no running program, or another terminal
		// generation's conversation: the terminal alone.
		codexIs("waiting", null);
		expect(kind()).toBe("opensInDure");
		codexIs("waiting", { ...running, terminalEpoch: "epoch-2" });
		expect(kind()).toBe("opensInDure");
		expect(codexTarget()?.prompt).toBeUndefined();
		codexIs("waiting");
		expect(kind()).toBe("prompt");
	});

	it("keep the agent the box writes to while its Host says nothing of it for a moment, and offer it to nobody else", () => {
		useStore.setState({ agents: [codex] });
		const kept = () => readQuickTargets("local\ncodex").find((each) => each.agentId === "codex");
		// No report of it, a program not running yet, another terminal
		// generation than its record names: nothing ended by any of them.
		for (const runtime of [null, { ...running, lifecycle: "starting" as const }, { ...running, terminalEpoch: "epoch-2" }]) {
			codexIs("waiting", runtime);
			expect(codexTarget()).toMatchObject({ recipient: { kind: "opensInDure", files: false } });
			expect(kept()).toMatchObject({
				recipient: { kind: "prompt", files: true },
				prompt: { agentId: "codex", sessionId: "session-codex", draft: nativeAgentChatDraftIdentity(codex), read: "" },
			});
		}
		// Back, it is the recipient it was, at a read of its conversation.
		codexIs("waiting");
		expect(kept()?.prompt?.read).toBe(codexTarget()?.prompt?.read);
		expect(kept()?.prompt?.read).not.toBe("");
	});

	it("let go of the agent the box writes to once Work shows it no composer for good", () => {
		useStore.setState({ agents: [codex] });
		const kind = () => readQuickTargets("local\ncodex").find((each) => each.agentId === "codex")?.recipient.kind;
		// Its session ended, and Work lists it no more; or its provider
		// signed out.
		codexIs("exited", { ...running, lifecycle: "exited" });
		expect(kind()).toBeUndefined();
		codexIs("signedOut");
		expect(kind()).toBe("opensInDure");
		// A new terminal generation's conversation, with no turn finished in it.
		codexIs("waiting", { ...running, turnCompletedCount: "0" });
		expect(kind()).toBe("opensInDure");
		// Its conversation, read, showed the terminal alone.
		codexIs("waiting");
		useQuickPrompt.getState().refuse("local\ncodex", readQuickTargets().find((each) => each.agentId === "codex")?.prompt?.read as string);
		expect(kind()).toBe("opensInDure");
	});

	it("open in Dure an agent whose draft left this window with its pane, and say so as soon as it has", () => {
		useStore.setState({ agents: [codex] });
		codexIs("waiting");
		const changed = vi.fn();
		const stop = followQuickTargets(changed);
		changed.mockClear();
		const transfer = {} as never;
		// On its way, the draft is still this window's composer's: read-only
		// there for now, and the agent stays the recipient it was.
		useStore.setState({ chatDraftMoves: { codex: { role: "source", transfer } } });
		expect(changed).not.toHaveBeenCalled();
		expect(codexTarget()?.recipient.kind).toBe("prompt");
		// Gone with its pane, Work's composer for the agent here takes no
		// words: neither does the box, also for one it wrote to.
		useStore.setState({ chatDraftMoves: { codex: { role: "departed", transfer } } });
		expect(changed).toHaveBeenCalledOnce();
		expect(codexTarget()).toMatchObject({ recipient: { kind: "opensInDure", files: false } });
		expect(readQuickTargets("local\ncodex").find((each) => each.agentId === "codex")?.prompt).toBeUndefined();
		stop();
	});

	it("open in Dure a fresh agent, whose Host has finished no turn, from the start", () => {
		useStore.setState({ agents: [codex] });
		for (const turnCompletedCount of ["0", undefined]) {
			codexIs("waiting", { ...running, turnCompletedCount });
			expect(codexTarget()).toMatchObject({ recipient: { kind: "opensInDure", files: false } });
			expect(codexTarget()?.prompt).toBeUndefined();
		}
		// Nothing was read to say so: no read of its conversation refused it.
		expect(useQuickPrompt.getState().none).toEqual({});
	});

	it("write to an agent whose Host has finished one turn, and say so as soon as it has", () => {
		useStore.setState({ agents: [codex] });
		codexIs("waiting", { ...running, turnCompletedCount: "0" });
		const changed = vi.fn();
		const stop = followQuickTargets(changed);
		changed.mockClear();
		useStore.setState({ sessionAgentRuntimeState: { [codex.sessionId]: { ...running, turnCompletedCount: "1" } } });
		expect(changed).toHaveBeenCalledOnce();
		expect(codexTarget()).toMatchObject({ recipient: { kind: "prompt" }, prompt: { agentId: "codex" } });
		stop();
	});

	it("open in Dure an agent whose conversation, read, showed the terminal alone, until it is read again", () => {
		useStore.setState({ agents: [codex] });
		codexIs("waiting");
		const read = codexTarget()?.prompt?.read as string;
		useQuickPrompt.getState().refuse("local\ncodex", read);
		expect(codexTarget()).toMatchObject({ recipient: { kind: "opensInDure", files: false } });
		expect(codexTarget()?.prompt).toBeUndefined();
		// The Host completed a turn: Work's column reads the conversation again.
		codexIs("waiting", { ...running, turnCompletedCount: "4" });
		expect(codexTarget()?.recipient.kind).toBe("prompt");
		expect(codexTarget()?.prompt?.read).not.toBe(read);
	});

	it("are followed when an agent's composer comes or goes with its Host's runtime, not with each of its reports", () => {
		useStore.setState({ agents: [codex] });
		codexIs("waiting");
		const changed = vi.fn();
		const stop = followQuickTargets(changed);
		changed.mockClear();
		// Another report of the same turn, at the same terminal generation.
		useStore.setState({ sessionAgentRuntimeState: { [codex.sessionId]: { ...running, revision: "2" } } });
		expect(changed).not.toHaveBeenCalled();
		useStore.setState({ sessionAgentRuntimeState: { [codex.sessionId]: { ...running, lifecycle: "exited" } } });
		expect(changed).toHaveBeenCalledOnce();
		stop();
		useStore.setState({ sessionAgentRuntimeState: { [codex.sessionId]: running } });
		expect(changed).toHaveBeenCalledOnce();
	});
});

/** A local Chat agent the person has no conversation with: Work shows its
 * own work, and its column there is its Chat composer. */
const chatty = agentFixture({
	id: "chatty",
	name: "chatty",
	provider: "claude",
	sessionId: "session-chatty",
	interactionProfile: {
		schemaVersion: 1,
		kind: "structured_protocol",
		backendProfileId: "local",
		interactionSessionId: "interaction-chatty",
	},
});
const CHATTY = "local\nchatty";
/** The project it runs in, on this computer. */
const project = { id: chatty.projectId, name: "api", path: "/repo", kind: "local" } as Project;
/** Chatty as the app's watcher shows it; nothing while it is unobserved. */
const chattyIs = (state?: AgentDisplayState) => useAgentAttention.setState({ displayStates: state ? { chatty: state } : {} });
/** Its recipient, as the box that writes to `chosen` lists it. */
const chattyTarget = (chosen?: string) => readQuickTargets(chosen).find((each) => each.agentId === "chatty");

describe("a Chat agent among the quick message box's recipients (#3098)", () => {
	const initial = useStore.getState();
	beforeEach(() => {
		useStore.setState({ agents: [chatty], projects: [project] });
		chattyIs("waiting");
	});
	afterEach(() => {
		useStore.setState({ projects: initial.projects, sshHosts: initial.sshHosts, pinnedPanes: initial.pinnedPanes });
		publishConversationPlace("chatty", undefined);
	});

	it("is written to through its Chat composer, whatever its session says of Send, and reads no session to be listed", () => {
		// Waiting, working, waiting on an approval or an answer, a turn that
		// failed, signed out, connecting: its column in Work shows the Chat
		// composer for each, and only that composer says whether it sends.
		for (const state of ["waiting", "working", "blocked", "input", "error", "signedOut", "connecting"] as const) {
			chattyIs(state);
			expect(chattyTarget()).toMatchObject({
				recipient: { id: CHATTY, kind: "prompt", files: true },
				prompt: {
					agentId: "chatty",
					sessionId: "session-chatty",
					draft: { agentId: "chatty", backendProfileId: "local", interactionSessionId: "interaction-chatty" },
					read: "",
					files: true,
					chat: true,
				},
			});
			expect(chattyTarget()?.place).toBeUndefined();
		}
		// No read of a conversation refuses it: it has no terminal to show alone.
		useQuickPrompt.getState().refuse(CHATTY, "");
		expect(chattyTarget()?.recipient.kind).toBe("prompt");
	});

	it("opens in Dure once its runtime ended, where Work still lists it, also for the box that wrote to it", () => {
		// Work leaves an ended agent out of its list, but for one the person
		// pinned.
		chattyIs("exited");
		expect(chattyTarget()).toBeUndefined();
		expect(chattyTarget(CHATTY)).toBeUndefined();
		useStore.setState({ pinnedPanes: { [agentPinKey("local", "chatty")]: true } });
		for (const chosen of [undefined, CHATTY]) {
			expect(chattyTarget(chosen)).toMatchObject({ recipient: { id: CHATTY, kind: "opensInDure", files: false } });
			expect(chattyTarget(chosen)?.prompt).toBeUndefined();
		}
		// Started again, it is the recipient it was.
		chattyIs("waiting");
		expect(chattyTarget()?.recipient.kind).toBe("prompt");
	});

	it("is kept by the box that writes to it while nothing says how it is, and offered to nobody else", () => {
		for (const state of [undefined, "unknown"] as const) {
			chattyIs(state);
			expect(chattyTarget()).toMatchObject({ recipient: { kind: "opensInDure", files: false } });
			expect(chattyTarget()?.prompt).toBeUndefined();
			expect(chattyTarget(CHATTY)).toMatchObject({
				recipient: { kind: "prompt", files: true },
				prompt: { agentId: "chatty", chat: true },
			});
			// Another's box keeps nothing of it.
			expect(chattyTarget("local\nlead")?.recipient.kind).toBe("opensInDure");
		}
	});

	it("opens in Dure once its draft left this window with its pane, also for the box that wrote to it", () => {
		const transfer = {} as never;
		// On its way, the draft is still this window's composer's.
		useStore.setState({ chatDraftMoves: { chatty: { role: "source", transfer } } });
		expect(chattyTarget()?.recipient.kind).toBe("prompt");
		useStore.setState({ chatDraftMoves: { chatty: { role: "departed", transfer } } });
		for (const chosen of [undefined, CHATTY]) {
			expect(chattyTarget(chosen)).toMatchObject({ recipient: { kind: "opensInDure", files: false } });
			expect(chattyTarget(chosen)?.prompt).toBeUndefined();
		}
	});

	it("takes files where it runs, and none in a cloud or where nothing says where it runs", () => {
		expect(chattyTarget()).toMatchObject({ recipient: { kind: "prompt", files: true }, prompt: { files: true } });
		// Its conversation runs in a cloud, as its session said once read.
		publishConversationPlace("chatty", "cloud");
		expect(chattyTarget()).toMatchObject({ recipient: { kind: "prompt", files: false }, prompt: { files: false } });
		publishConversationPlace("chatty", undefined);
		// The app has no project of it.
		useStore.setState({ projects: [] });
		expect(chattyTarget()).toMatchObject({ recipient: { kind: "prompt", files: false }, prompt: { files: false } });
	});

	it("is followed as its composer comes or goes: with how it is, with its draft, and with where its files go", () => {
		const changed = vi.fn();
		const stop = followQuickTargets(changed);
		const told = (change: () => void) => {
			changed.mockClear();
			change();
			return changed.mock.calls.length > 0;
		};
		// Its runtime ended; nothing says how it is; it is back.
		expect(told(() => chattyIs("exited"))).toBe(true);
		expect(told(() => chattyIs())).toBe(true);
		expect(told(() => chattyIs("working"))).toBe(true);
		// Its draft left with its pane.
		const transfer = {} as never;
		expect(told(() => useStore.setState({ chatDraftMoves: { chatty: { role: "source", transfer } } }))).toBe(false);
		expect(told(() => useStore.setState({ chatDraftMoves: { chatty: { role: "departed", transfer } } }))).toBe(true);
		expect(told(() => useStore.setState({ chatDraftMoves: {} }))).toBe(true);
		// Its conversation turned out to run in a cloud, which takes no files.
		expect(told(() => publishConversationPlace("chatty", "cloud"))).toBe(true);
		expect(chattyTarget()?.recipient.files).toBe(false);
		// The Hosts changed, and nothing of where its files go did.
		expect(told(() => useStore.setState({ sshHosts: [] }))).toBe(false);
		publishConversationPlace("chatty", undefined);
		// Gone with how it is and back with its draft: told both times.
		chattyIs("exited");
		useStore.setState({ chatDraftMoves: { chatty: { role: "departed", transfer } } });
		chattyIs("waiting");
		expect(chattyTarget()?.recipient.kind).toBe("opensInDure");
		expect(told(() => useStore.setState({ chatDraftMoves: {} }))).toBe(true);
		expect(chattyTarget()?.recipient.kind).toBe("prompt");
		stop();
		expect(told(() => chattyIs("exited"))).toBe(false);
	});
});

describe("an agent's pane, opened from the quick message box (#3098)", () => {
	it("brings this window forward first, then shows the agent's pane, and says whether there was a place for one", async () => {
		forward.did = [];
		expect(await openAgentPane("chatty")).toBe(true);
		expect(forward.did).toEqual(["window forward", "pane of chatty"]);
		forward.revealed = false;
		try {
			expect(await openAgentPane("gone")).toBe(false);
		} finally {
			forward.revealed = true;
		}
	});
});
