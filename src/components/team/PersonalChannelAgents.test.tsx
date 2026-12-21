// @vitest-environment jsdom
//
// The personal workspace's first page and a channel's Add agents (#2651),
// over the Channels QA fixture: the computer runs a few agents, one of them
// in a server's project.

import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { activityLabel } from "@/components/agents/StatusBits";
import { t } from "@/lib/i18n";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import { TeamChannelsQaRoot } from "@/qa/teamChannels";
import { useStore } from "@/store";

vi.mock("@/lib/team/chatViews", () => ({ chatViewTeller: () => vi.fn() }));
vi.mock("@/components/common/useElementShown", () => ({ useElementShown: () => true }));
vi.mock("@/lib/workspace/window/currentWindowFocus", () => ({
	currentWindowIsFocused: () => true,
	subscribeCurrentWindowFocus: () => () => {},
}));

const held = useStore.getState();
const [WORKING, WAITING, OFFLINE] = (["working", "waiting", "exited"] as const).map(activityLabel);

beforeEach(() => {
	useChannelsView.setState(useChannelsView.getInitialState(), true);
});
afterEach(() => {
	cleanup();
	useStore.setState({ agents: held.agents, projects: held.projects, agentActivity: held.agentActivity });
});

const choices = (scope: Pick<typeof screen, "getAllByRole"> = screen) =>
	scope.getAllByRole("checkbox").map((box) => [box.textContent, box.getAttribute("aria-checked")]);
/** The first page's one form, apart from the sidebar's own Create a channel. */
const start = () => within(screen.getByRole("form", { name: t("team.personal.start.title") }));

describe("the personal workspace's first page", () => {
	it("makes a channel and adds agents in one step, the leads that run now first and chosen", async () => {
		render(<TeamChannelsQaRoot scenario="personal" />);
		expect(screen.getByRole("heading", { name: t("team.personal.start.title") })).toBeTruthy();
		// The one on a server isn't offered; the line says why.
		// The lead that runs (another agent has it as its manager) is chosen;
		// the other agents that run come next, then the rest.
		expect(choices(start())).toEqual([
			[`Release lead${WORKING}`, "true"],
			[`Docs${WAITING}`, "false"],
			[`Fix the login redirect${WORKING}`, "false"],
			[`Triage${OFFLINE}`, "false"],
		]);
		expect(screen.getByText(t("team.personal.otherBackends"))).toBeTruthy();
		const create = start().getByRole("button", { name: t("team.sidebar.createChannel") });
		expect(create.hasAttribute("disabled")).toBe(true);

		fireEvent.change(start().getByRole("textbox", { name: t("team.sidebar.channelName") }), {
			target: { value: "launch" },
		});
		fireEvent.click(start().getByRole("checkbox", { name: /^Triage/ }));
		await act(async () => {
			fireEvent.click(create);
		});

		// The channel is open, with the person and the two chosen. Empty, it
		// says how agents post there and that what the person writes reaches
		// none of them yet; the sidebar has no empty Direct messages.
		expect(screen.getByRole("region", { name: "#launch" })).toBeTruthy();
		expect(screen.getByText("dure channel post").tagName).toBe("CODE");
		expect(screen.queryByText(t("team.conversation.emptyHint"))).toBeNull();
		expect(screen.queryByText(t("team.sidebar.directMessages"))).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: t("team.members.show", { count: "3" }) }));
		const panel = within(screen.getByRole("complementary"));
		expect(panel.getByText("Release lead")).toBeTruthy();
		expect(panel.getByText("Triage")).toBeTruthy();
		expect(panel.queryByText("Docs")).toBeNull();
	});

	it("offers in a channel's members only the agents not in it yet, none chosen", async () => {
		render(<TeamChannelsQaRoot scenario="personal" />);
		fireEvent.change(start().getByRole("textbox", { name: t("team.sidebar.channelName") }), {
			target: { value: "ops" },
		});
		await act(async () => {
			fireEvent.click(start().getByRole("button", { name: t("team.sidebar.createChannel") }));
		});
		fireEvent.click(screen.getByRole("button", { name: t("team.members.show", { count: "2" }) }));
		const panel = within(screen.getByRole("complementary"));
		fireEvent.click(panel.getByRole("button", { name: t("team.personal.addAgents") }));
		expect(choices(panel)).toEqual([
			[`Docs${WAITING}`, "false"],
			[`Fix the login redirect${WORKING}`, "false"],
			[`Triage${OFFLINE}`, "false"],
		]);
		const add = panel.getByRole("button", { name: t("team.personal.add") });
		expect(add.hasAttribute("disabled")).toBe(true);
		fireEvent.click(panel.getByRole("checkbox", { name: /^Triage/ }));
		await act(async () => {
			fireEvent.click(add);
		});
		expect(panel.getByText("Triage")).toBeTruthy();
		expect(screen.getByRole("button", { name: t("team.members.show", { count: "3" }) })).toBeTruthy();
	});
});
