// @vitest-environment jsdom

import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@/lib/team/direct/appDirectConversations", () => ({
	directConversations: () => ({ getState: () => ({ rows: [] }), workspaceOf: () => undefined }),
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

	it("puts the conversation the person just started from New first", async () => {
		active(at + 1_000, at);
		useWorkNewStore.setState({ started: { profile: "local", agentId: second.id } as StartedNewAgent });
		expect(await ids()).toEqual([second.id, first.id]);
	});
});
