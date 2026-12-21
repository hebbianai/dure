// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
} from "@testing-library/react";
import { createDockview, type DockviewApi } from "dockview-react";
import { afterEach, describe, expect, it } from "vitest";
import { PaneWorkersChip } from "@/components/workspace/PaneWorkersChip";
import { TooltipProvider } from "@/components/ui/tooltip";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { t } from "@/lib/i18n";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { useStore } from "@/store";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

const initial = {
	store: useStore.getState(),
	attention: useAgentAttention.getState(),
	work: useWorkConversationStore.getState(),
	workSide: useWorkSideStore.getState(),
	sidebar: useWindowSidebarStore.getState(),
};
const disposers: (() => void)[] = [];
afterEach(() => {
	cleanup();
	for (const dispose of disposers.splice(0).reverse()) dispose();
	useStore.setState(initial.store, true);
	useAgentAttention.setState(initial.attention, true);
	useWorkConversationStore.setState(initial.work, true);
	useWorkSideStore.setState(initial.workSide, true);
	useWindowSidebarStore.setState(initial.sidebar, true);
});

const leadSession = { sessionId: "session-lead", workspaceId: "workspace-1" };

function worker(id: string): Agent {
	return agentFixture({
		id,
		name: id,
		runtimeBinding: managedBindingFixture({
			sessionId: `session-${id}`,
			createIdempotencyKey: `create-${id}`,
		}),
		runParent: { ...leadSession, leadAgentId: "lead" },
	});
}

function space(): DockviewApi {
	const element = document.createElement("div");
	document.body.append(element);
	const api = createDockview(element, {
		createComponent: () => ({
			element: document.createElement("div"),
			init() {},
		}),
	});
	api.layout(1280, 720);
	disposers.push(() => {
		api.dispose();
		element.remove();
	});
	return api;
}

function openPane(api: DockviewApi, agentId: string) {
	return api.addPanel({
		id: `pane-${agentId}`,
		component: "agent",
		params: { agentRef: { agentId } },
	});
}

function chip(api: DockviewApi, agentId: string) {
	return render(
		<TooltipProvider>
			<PaneWorkersChip
				api={api}
				desktopId="space-1"
				panelId={`pane-${agentId}`}
				agentId={agentId}
			/>
		</TooltipProvider>,
	);
}

describe("PaneWorkersChip", () => {
	it("counts the lead's live workers with no pane here, names who needs a person, and follows panes as they open", () => {
		useStore.setState({
			agents: [
				agentFixture({
					id: "lead",
					name: "lead",
					runtimeBinding: managedBindingFixture(leadSession),
				}),
				worker("work-1"),
				worker("work-2"),
				worker("work-3"),
				worker("work-4"),
			],
		});
		useAgentAttention.setState({
			displayStates: { "work-3": "blocked", "work-4": "exited" },
		});
		const api = space();
		openPane(api, "lead");
		openPane(api, "work-1");

		chip(api, "lead");
		const needYou = t("agents.row.managedNeedYou.one");
		const two = screen.getByRole("button", {
			name: `${t("workspace.pane.workersWithoutPane.other", { n: 2 })} · ${needYou}`,
		});
		expect(two.textContent).toContain(needYou);
		expect(
			two.querySelector('.agent-status-dot[data-agent-tone="attention"]'),
		).toBeTruthy();

		act(() => {
			openPane(api, "work-2");
		});
		const one = screen.getByRole("button", {
			name: `${t("workspace.pane.workersWithoutPane.one")} · ${needYou}`,
		});

		useWorkSideStore.setState({ byRow: new Map() });
		fireEvent.click(one);
		expect(useWorkConversationStore.getState().selected).toBe("local\nlead");
		expect(useWorkSideStore.getState().byRow.get("local\nlead")).toEqual({
			open: true,
			tab: "team",
		});
		expect(useWindowSidebarStore.getState().tab).toBe("work");

		// A person answered: the chip is quiet again.
		act(() => {
			useAgentAttention.setState({
				displayStates: { "work-3": "working", "work-4": "exited" },
			});
		});
		const quiet = screen.getByRole("button", {
			name: t("workspace.pane.workersWithoutPane.one"),
		});
		expect(quiet.querySelector(".agent-status-dot")).toBeNull();

		act(() => {
			openPane(api, "work-3");
		});
		expect(screen.queryByRole("button")).toBeNull();
	});

	it("draws nothing on a pane that leads no one", () => {
		useStore.setState({ agents: [agentFixture({ id: "solo", name: "solo" })] });
		const api = space();
		openPane(api, "solo");
		const { container } = chip(api, "solo");
		expect(container.innerHTML).toBe("");
	});
});
