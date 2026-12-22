// @vitest-environment jsdom

import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@/lib/team/direct/appDirectConversations", () => ({
	directConversations: () => ({ getState: () => ({ rows: [], sources: [] }), workspaceOf: () => undefined }),
}));

import { workListCommand } from "@/lib/cli/cliWorkList";
import type { StartedNewAgent } from "@/lib/work/newAgentDraft";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { noChoices } from "@/lib/work/workSections";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";

// Two agents that never wrote to the person, and whose making was not kept.
const first = agentFixture({ id: "agent-first-aaaaaaaa", sessionId: "s-first" });
const second = agentFixture({ id: "agent-second-aaaaaaaa", sessionId: "s-second" });
const at = 1_797_000_000_000;
const active = (firstAt: number, secondAt: number) =>
	useStore.setState({
		sessionActivity: { "s-first": { text: "one", at: firstAt }, "s-second": { text: "two", at: secondAt } },
	});
/** The agents of the list the app answers `dure client work list` with. */
const ids = async () =>
	(await workListCommand({ schemaVersion: 1, operation: "list" })).rows.map((row) => row.agentId);

describe("the Work list the CLI reads stands in the screen's order (#2651)", () => {
	beforeEach(() => {
		vi.spyOn(useStore.persist, "hasHydrated").mockReturnValue(true);
		vi.spyOn(useWorkListChoices.persist, "hasHydrated").mockReturnValue(true);
		useWorkListChoices.setState(noChoices);
		useWorkNewStore.setState({ started: null });
		useStore.setState({ agents: [first, second], projects: [], sessionActivity: {} });
	});

	it("orders agents without words by their latest activity, either way round", async () => {
		active(at + 1_000, at);
		expect(await ids()).toEqual([first.id, second.id]);
		active(at, at + 1_000);
		expect(await ids()).toEqual([second.id, first.id]);
	});

	it("reads each backend's agent by its own sessions, though two have one id (#3259)", async () => {
		const there = agentFixture({
			id: first.id,
			sessionId: "s-second",
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId: "server",
				interactionSessionId: "interaction-there",
			},
		});
		useStore.setState({ agents: [first, there] });
		const profiles = async () =>
			(await workListCommand({ schemaVersion: 1, operation: "list" })).rows.map((row) => row.profile);
		active(at + 1_000, at);
		expect(await profiles()).toEqual(["local", "server"]);
		active(at, at + 1_000);
		expect(await profiles()).toEqual(["server", "local"]);
	});

	it("puts the conversation the person just started from New first", async () => {
		active(at + 1_000, at);
		useWorkNewStore.setState({ started: { profile: "local", agentId: second.id } as StartedNewAgent });
		expect(await ids()).toEqual([second.id, first.id]);
	});
});
