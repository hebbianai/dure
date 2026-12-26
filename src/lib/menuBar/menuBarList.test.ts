// @vitest-environment jsdom
// The menu's rows as it reads them from the app's stores (#3098): agents on
// two backends can have one id (#3259), and the menu tells them apart by
// their row, never by the id alone.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MenuBarNativeModel, MenuBarPixels } from "@/lib/ipc/menuBar";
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

import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentTitle } from "@/lib/agents/agentTitle";
import { t } from "@/lib/i18n";
import { installMenuBarItem } from "@/lib/menuBar/menuBarItem";
import { type MenuBarTarget, menuBarCopy } from "@/lib/menuBar/menuBarModel";
import { useTeamUnread } from "@/lib/team/teamUnreadStore";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { readWorkConversationList } from "@/lib/work/workRows";
import { changeRow, noChoices } from "@/lib/work/workSections";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

/** The agent `lead` as the backend `profile` runs it. */
function lead(profile: string, provider: Agent["provider"]): Agent {
	return agentFixture({
		id: "lead",
		name: "lead",
		provider,
		sessionId: `session-${profile}`,
		runtimeBinding: { runtime: "hmux_managed_v1", source: profile === "local" ? "local" : "ssh", backendProfileId: profile },
	} as Partial<Agent>);
}

/** The person's conversation with `lead` on the backend `profile`. */
function conversation(profile: string, unread: number): DirectConversation {
	return {
		conversation: `dm-lead-${profile}`,
		kind: "dm",
		with: [
			{ principal: "p-person", kind: "person" },
			{ principal: `p-lead-${profile}`, kind: "agent", agentId: "lead", name: "lead" },
		],
		newest: { seq: 1, atMs: profile === "local" ? 2_000 : 1_000, author: `p-lead-${profile}`, text: "", files: 0 },
		unread,
		lastReadSeq: 0,
		key: `${profile} dm-lead`,
		source: profile === "local" ? { profile } : { profile, server: "Build server" },
		notSent: false,
	};
}

const initialAgents = useStore.getState().agents;
const stops: (() => void)[] = [];

function install() {
	const sent: MenuBarNativeModel[] = [];
	let chosen: ((id: string) => void) | undefined;
	const opened: MenuBarTarget[] = [];
	const stop = installMenuBarItem({
		platform: "macos",
		available: () => true,
		show: async (model) => {
			sent.push(model);
			return "shown";
		},
		onChosen: async (listener) => {
			chosen = listener;
			return () => undefined;
		},
		draw: async (): Promise<MenuBarPixels> => ({ width: 1, height: 1, rgba: "AAAAAA==" }),
		look: { read: () => ({ dark: false, pixelRatio: 2 }), follow: () => () => undefined },
		followLanguage: () => () => undefined,
		copy: menuBarCopy,
		open: async (target) => {
			opened.push(target);
		},
		defer: (run) => run(),
	});
	stops.push(stop);
	/** The conversation rows of the last menu, by their text: the avatar each
	 * shows and the id each is chosen by. */
	const rows = () =>
		(sent[sent.length - 1]?.items ?? []).flatMap((item) =>
			item.kind === "item" && item.id.startsWith("conversation:")
				? [{ id: item.id, text: item.text, picture: item.picture ?? "" }]
				: [],
		);
	return { rows, opened, title: () => sent[sent.length - 1]?.title, choose: (id: string) => chosen?.(id) };
}

/** What the menu calls the lead of the backend `profile`. */
function named(profile: string): string {
	const app = useStore.getState().agents.find((agent) => agent.sessionId === `session-${profile}`);
	if (!app) throw new Error(`no lead on ${profile}`);
	const computer = profile === "local" ? t("common.backend.thisComputer") : "Build server";
	return menuBarCopy().withDetail(agentTitle(app, useStore.getState()), computer);
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

beforeEach(() => {
	useStore.setState({ agents: [lead("local", "claude"), lead("build", "codex")] });
	useAgentAttention.setState({ displayStates: {} });
});

afterEach(() => {
	for (const stop of stops.splice(0)) stop();
	useStore.setState({ agents: initialAgents });
	useAgentAttention.setState(useAgentAttention.getInitialState(), true);
	useTeamUnread.setState(useTeamUnread.getInitialState(), true);
	useWorkListChoices.setState(noChoices);
	useFailedStarts.setState(useFailedStarts.getInitialState(), true);
	direct.rows = [];
});

it("clears the menu bar number when the only unread conversation is hidden and restores it with the row", async () => {
	direct.rows = [conversation("build", 2)];
	const row = readWorkConversationList().rows.find((row) => row.direct)!;
	const menu = install();
	await settle();
	expect(menu.title()).toBe("2");
	useWorkListChoices.setState(changeRow(noChoices, row, { operation: "hide" }));
	await settle();
	expect(menu.title()).toBeNull();
	expect(menu.rows().map(({ text }) => text)).not.toContain(named("build"));
	useWorkListChoices.setState((choices) => changeRow(choices, row, { operation: "restore" }));
	await settle();
	expect(menu.title()).toBe("2");
	expect(menu.rows().map(({ text }) => text)).toContain(named("build"));
});

it("distinguishes waiting children of one name by their computers", async () => {
	for (const profile of ["local", "build"]) {
		useFailedStarts.getState().keep(`${profile}\nchild`, undefined, {
			agentId: "child", name: "Review", unlisted: { profile, sinceMs: 1 },
		});
	}
	const menu = install();
	await settle();
	expect(menu.rows().map(({ text }) => text)).toContain(menuBarCopy().withDetail("Review", "Build server"));
});

describe("two agents of one id on two backends (#3259)", () => {
	it("are two rows, each named with its computer and each opening its own conversation", async () => {
		direct.rows = [conversation("local", 0), conversation("build", 0)];
		const menu = install();
		await settle();
		const [here, there] = menu.rows();
		expect([here.text, there.text]).toEqual([named("local"), named("build")]);
		expect(here.id).not.toBe(there.id);
		menu.choose(here.id);
		menu.choose(there.id);
		await settle();
		expect(menu.opened).toEqual([
			{
				kind: "conversation",
				key: "local\nlead",
				place: { organization: "org-local", conversation: "dm-lead-local" },
				agentId: "lead",
			},
			{
				kind: "conversation",
				key: "build\nlead",
				place: { organization: "org-build", conversation: "dm-lead-build" },
				agentId: "lead",
			},
		]);
	});

	it("each shows its own unread mark and its own provider", async () => {
		// Words of this computer's lead wait unread; the server's lead has none.
		useTeamUnread.setState({ channels: 0, agents: 1, unreadFrom: ["lead"] });
		direct.rows = [conversation("local", 0), conversation("build", 0)];
		const menu = install();
		await settle();
		const [here, there] = menu.rows();
		expect(here.picture).toMatch(/^avatar:shape:claude:waits:/);
		expect(there.picture).toMatch(/^avatar:shape:codex:rests:/);
	});

	it("keeps the server's unread words its own when this computer's lead has none", async () => {
		direct.rows = [conversation("local", 0), conversation("build", 2)];
		const menu = install();
		await settle();
		const marks = Object.fromEntries(menu.rows().map((row) => [row.text, row.picture.split(":")[3]]));
		expect(marks).toEqual({ [named("build")]: "waits", [named("local")]: "rests" });
	});
});
