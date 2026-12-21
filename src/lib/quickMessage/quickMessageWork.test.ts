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

import { agentTitle } from "@/lib/agents/agentTitle";
import { t } from "@/lib/i18n";
import { readQuickTargets } from "@/lib/quickMessage/quickMessageWork";
import { draftPlace } from "@/lib/team/composerDrafts";
import { conversationKey } from "@/lib/team/teamModel";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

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

const initialAgents = useStore.getState().agents;

beforeEach(() => {
	useStore.setState({ agents: [agent("lead", "local"), agent("lead", "build")] });
	direct.rows = [conversation("local"), conversation("build")];
});

afterEach(() => {
	useStore.setState({ agents: initialAgents });
	useWorkListChoices.setState(useWorkListChoices.getInitialState(), true);
	direct.rows = [];
});

describe("the quick message box's recipients (#3098)", () => {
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
});
