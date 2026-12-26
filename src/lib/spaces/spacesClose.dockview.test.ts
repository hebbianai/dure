// @vitest-environment jsdom
import { createDockview } from "dockview-react";
import { expect, it, vi } from "vitest";
import { hmux } from "@/lib/ipc";
import { closeSpacePanes } from "@/lib/spaces/closeSpacePanes";
import {
	registerDockview,
	unregisterDockview,
} from "@/lib/workspace/dock/dockRegistry";
import { useStore } from "@/store";
import type { Agent } from "@/types";

vi.mock("@tauri-apps/api/window", () => ({
	getCurrentWindow: () => ({ label: "main" }),
}));

it("closes only the agent view and leaves its running session and registration alone", async () => {
	const stop = vi.spyOn(hmux, "stopManaged");
	const end = vi.spyOn(hmux, "terminateStandalone");
	const depart = vi.spyOn(hmux, "departPaneGracefully");
	const api = createDockview(document.createElement("div"), {
		createComponent: () => ({
			element: document.createElement("div"),
			init() {},
		}),
	});
	const agent = {
		id: "kept",
		sessionId: "running",
		worktreePath: "/project",
	} as Agent;
	registerDockview("here", api);
	try {
		api.layout(800, 500);
		api.addPanel({
			id: "slot",
			component: "agent",
			params: { agentRef: { agentId: agent.id } },
		});
		useStore.setState({ agents: [agent], layouts: { here: api.toJSON() } });
		const result = await closeSpacePanes([
			{ panelId: "slot", desktopId: "here", kind: "agent", agentId: agent.id },
		]);
		expect(result.failed).toEqual([]);
		expect(api.getPanel("slot")).toBeUndefined();
		expect(useStore.getState().agents).toEqual([agent]);
		expect(stop).not.toHaveBeenCalled();
		expect(end).not.toHaveBeenCalled();
		expect(depart).not.toHaveBeenCalled();
	} finally {
		unregisterDockview("here", api);
		api.dispose();
		vi.restoreAllMocks();
	}
});

it("ends only the confirmed local terminal and rejects a retargeted slot", async () => {
	const binding = {
		schemaVersion: 1,
		runtime: "hmux_standalone_v1",
		source: "local",
		hostId: "local",
		sessionId: "session",
		workspaceId: "w",
	};
	const end = vi
		.spyOn(hmux, "terminateStandalone")
		.mockResolvedValue(undefined);
	const term = {
		panelId: "slot",
		desktopId: "saved",
		kind: "term",
		component: "terminal",
		standalone: true,
		sourceSessionId: "session",
		sourceWorkspaceId: "w",
	};
	const saved = {
		panels: {
			slot: {
				contentComponent: "terminal",
				params: { binding, sessionId: "session" },
			},
			tool: { contentComponent: "browser", title: "Browser" },
		},
	};
	try {
		useStore.setState({ layouts: { saved } });
		const stale = { ...term, sourceSessionId: "former" };
		expect((await closeSpacePanes([stale])).failed).toEqual([stale]);
		expect(end).not.toHaveBeenCalled();
		expect(useStore.getState().layouts.saved).toEqual(saved);
		expect((await closeSpacePanes([term])).failed).toEqual([]);
		expect(end).toHaveBeenCalledExactlyOnceWith("session", "w");
		expect(useStore.getState().layouts.saved).toMatchObject({
			panels: { tool: saved.panels.tool },
		});
		expect(useStore.getState().layouts.saved).not.toHaveProperty("panels.slot");
	} finally {
		vi.restoreAllMocks();
	}
});

it("keeps a managed replacement and continues to the next pane after a failed close", async () => {
	const agent = {
		contentComponent: "agent",
		params: { agentRef: { agentId: "replacement" } },
	};
	const stale = {
		panelId: "converted",
		desktopId: "mixed",
		kind: "term",
		component: "terminal",
		standalone: true,
		sourceSessionId: "session",
		sourceWorkspaceId: "w",
	};
	const tool = {
		panelId: "git",
		desktopId: "mixed",
		kind: "tool",
		component: "git",
	};
	const end = vi
		.spyOn(hmux, "terminateStandalone")
		.mockResolvedValue(undefined);
	try {
		useStore.setState({
			layouts: {
				mixed: {
					panels: { converted: agent, git: { contentComponent: "git" } },
				},
			},
		});
		expect((await closeSpacePanes([stale, tool])).failed).toEqual([stale]);
		expect(useStore.getState().layouts.mixed).toMatchObject({
			panels: { converted: agent },
		});
		expect(useStore.getState().layouts.mixed).not.toHaveProperty("panels.git");
		expect(end).not.toHaveBeenCalled();
	} finally {
		vi.restoreAllMocks();
	}
});
