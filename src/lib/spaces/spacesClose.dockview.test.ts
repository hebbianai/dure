// @vitest-environment jsdom
import { createDockview } from "dockview-react";
import { afterEach, expect, it, vi } from "vitest";
import { hmux, type HmuxSessionSummary } from "@/lib/ipc";
import { orderedPaneSlots } from "./paneLayoutOrder";
import { HMUX_LOCAL_SHELL_WORKSPACE_ID as workspaceId } from "@/lib/hmux/identity/hmuxProviderSessionSource";
import {
	onLayoutPush,
	projectPushedLayout,
} from "@/lib/workspace/layout/layoutPushChannel";
import { closeSpacePanes } from "@/lib/spaces/closeSpacePanes";
import {
	registerDockview,
	unregisterDockview,
} from "@/lib/workspace/dock/dockRegistry";
import { useHiddenPanes } from "@/lib/workspace/pane/hiddenPanesStore";
import { useStore } from "@/store";
import type { Agent } from "@/types";

vi.mock("@tauri-apps/api/window", () => ({
	getCurrentWindow: () => ({ label: "main" }),
}));

it("closes only the agent view and leaves its running session and registration alone", async () => {
	const stop = vi.spyOn(hmux, "stopManaged");
	const exact = vi.spyOn(hmux, "terminateExact");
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
		expect(exact).not.toHaveBeenCalled();
		expect(end).not.toHaveBeenCalled();
		expect(depart).not.toHaveBeenCalled();
	} finally {
		unregisterDockview("here", api);
		api.dispose();
		vi.restoreAllMocks();
	}
});

it("drops a hidden pane's entry although another window's save rebuilt it meanwhile", async () => {
	const agent = { id: "kept", sessionId: "running" } as Agent;
	const reread = (at?: number) =>
		useHiddenPanes.setState(({ hidden }) => ({
			hidden: { kept: { ...hidden.kept, at: at ?? hidden.kept.at } },
		}));
	const pane = {
		panelId: "slot",
		desktopId: "saved",
		kind: "agent",
		agentId: agent.id,
		hidden: true,
	};
	const layouts = {
		saved: {
			panels: {
				slot: {
					contentComponent: "agent",
					params: { agentRef: { agentId: agent.id } },
				},
			},
		},
	};
	const seed = () => {
		useStore.setState({ agents: [agent], layouts });
		useHiddenPanes.setState({
			hidden: { kept: { paneId: "slot", desktopId: "saved", at: 1 } },
		});
	};
	let stop = () => {};
	try {
		seed();
		stop = useStore.subscribe(() => reread());
		expect((await closeSpacePanes([pane])).failed).toEqual([]);
		expect(useHiddenPanes.getState().hidden).toEqual({});
		stop();

		// Hidden again while the first close ran: that entry is a new one.
		seed();
		stop = useStore.subscribe(() => reread(2));
		await closeSpacePanes([pane]);
		expect(useHiddenPanes.getState().hidden.kept?.at).toBe(2);
	} finally {
		stop();
		useHiddenPanes.setState({ hidden: {} });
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
	const { end, inspect, session } = shell("hmux_standalone_v1");
	inspect.mockResolvedValue([
		{
			outcome: "found",
			session: { ...session, sessionId: "session", workspaceId: "w" },
		},
	]);
	const term = {
		panelId: "slot",
		desktopId: "saved",
		kind: "term",
		component: "terminal",
		localShellRuntime: "hmux_standalone_v1" as const,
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
		expect(end).toHaveBeenCalledExactlyOnceWith(
			"session",
			"w",
			"gen-1",
			"standalone",
		);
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
		localShellRuntime: "hmux_standalone_v1" as const,
		sourceSessionId: "session",
		sourceWorkspaceId: "w",
	};
	const tool = {
		panelId: "git",
		desktopId: "mixed",
		kind: "tool",
		component: "git",
	};
	const end = vi.spyOn(hmux, "terminateExact");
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

afterEach(() => {
	vi.restoreAllMocks();
	useStore.setState({ agents: [], layouts: {} });
});

function shell(runtime = "hmux_managed_v1") {
	const binding = {
		schemaVersion: 1,
		runtime,
		source: "local",
		hostId: "local",
		sessionId: "server",
		workspaceId,
	};
	const params = { sessionId: binding.sessionId, binding };
	const layout = { panels: { slot: { contentComponent: "terminal", params } } };
	useStore.setState({ layouts: { saved: layout } });
	const [slot] = orderedPaneSlots("saved", layout);
	const item = {
		...slot,
		kind: "term",
		sourceSessionId: slot.sessionId,
		sourceWorkspaceId: workspaceId,
	};
	const session = {
		sessionId: "server",
		workspaceId,
		terminalEpoch: "gen-1",
		sessionClass: runtime === "hmux_standalone_v1" ? "standalone" : "managed",
		lifecycle: "ready",
		outputSeq: "1",
		capabilities: [],
	} satisfies HmuxSessionSummary;
	const inspect = vi
		.spyOn(hmux, "inspectSessionsExact")
		.mockResolvedValue([{ outcome: "found", session }]);
	const end = vi
		.spyOn(hmux, "terminateExact")
		.mockImplementation(
			async (sessionId, workspaceId, terminalEpoch, sessionClass) => ({
				sessionId,
				workspaceId,
				terminalEpoch,
				sessionClass,
				outcome: "terminated" as const,
			}),
		);
	return { layout, item, session, inspect, end, params };
}

it.each(["hmux_managed_v1", "hmux_standalone_v1", "hmux_session_v1"])(
	"ends the exact local shell before closing its view (%s)",
	async (runtime) => {
		const { item, session, end, layout } = shell(runtime);
		end.mockImplementationOnce(
			async (sessionId, workspaceId, terminalEpoch, sessionClass) => {
				expect(useStore.getState().layouts.saved).toEqual(layout);
				return {
					sessionId,
					workspaceId,
					terminalEpoch,
					sessionClass,
					outcome: "terminated",
				};
			},
		);
		expect((await closeSpacePanes([item])).failed).toEqual([]);
		expect(end).toHaveBeenCalledExactlyOnceWith(
			"server",
			workspaceId,
			"gen-1",
			session.sessionClass,
		);
		expect(useStore.getState().layouts.saved).not.toHaveProperty("panels.slot");
	},
);

it("keeps the live and saved pane when termination fails", async () => {
	const { item, end, params } = shell();
	const api = createDockview(document.createElement("div"), {
		createComponent: () => ({
			element: document.createElement("div"),
			init() {},
		}),
	});
	registerDockview("saved", api);
	try {
		api.layout(800, 500);
		const panel = api.addPanel({ id: "slot", component: "terminal", params });
		useStore.setState({ layouts: { saved: api.toJSON() } });
		end.mockRejectedValueOnce(new Error("refused"));
		expect((await closeSpacePanes([item])).failed).toEqual([item]);
		expect(end).toHaveBeenCalledOnce();
		expect(api.getPanel("slot")).toBe(panel);
		expect(useStore.getState().layouts.saved).toHaveProperty("panels.slot");
	} finally {
		unregisterDockview("saved", api);
		api.dispose();
	}
});

it("closes an already exited terminal without asking the Host to stop it again", async () => {
	const { item, inspect, end, session } = shell();
	inspect.mockResolvedValueOnce([
		{
			outcome: "found",
			session: { ...session, lifecycle: "exited", sessionClass: undefined },
		},
	]);
	expect((await closeSpacePanes([item])).failed).toEqual([]);
	expect(inspect).toHaveBeenCalledOnce();
	expect(end).not.toHaveBeenCalled();
	expect(useStore.getState().layouts.saved).not.toHaveProperty("panels.slot");
});

it("closes a retired shell only when exact inspection confirms absence", async () => {
	const { item, inspect, end } = shell();
	inspect.mockResolvedValueOnce([
		{ outcome: "not_found", sessionId: "server", workspaceId },
	]);
	expect((await closeSpacePanes([item])).failed).toEqual([]);
	expect(inspect).toHaveBeenCalledOnce();
	expect(end).not.toHaveBeenCalled();
	expect(useStore.getState().layouts.saved).not.toHaveProperty("panels.slot");
});

it("preserves the row on a failed lookup", async () => {
	const { item, inspect, end, layout } = shell();
	inspect.mockRejectedValueOnce(new Error("offline"));
	expect((await closeSpacePanes([item])).failed).toEqual([item]);
	expect(end).not.toHaveBeenCalled();
	expect(useStore.getState().layouts.saved).toEqual(layout);
});

it("rejects adoption into an agent while the Host is being inspected", async () => {
	const { item, inspect, end, session } = shell();
	const replacement = {
		panels: {
			slot: {
				contentComponent: "agent",
				params: { agentRef: { agentId: "new" } },
			},
		},
	};
	inspect.mockImplementationOnce(async () => {
		useStore.setState({ layouts: { saved: replacement } });
		return [{ outcome: "found", session }];
	});
	expect((await closeSpacePanes([item])).failed).toEqual([item]);
	expect(end).not.toHaveBeenCalled();
	expect(useStore.getState().layouts.saved).toEqual(replacement);
});

it("does not confuse a remote agent and a local shell with the same session ID", async () => {
	const { item, end } = shell();
	useStore.setState({
		agents: [
			{ id: "remote", sessionId: "server", sessionKind: "ssh" } as Agent,
		],
	});
	expect((await closeSpacePanes([item])).failed).toEqual([]);
	expect(end).toHaveBeenCalledExactlyOnceWith(
		"server",
		workspaceId,
		"gen-1",
		"managed",
	);
});

it("never ends a local shell now registered to an agent even before its pane updates", async () => {
	const { item, end, layout, params } = shell();
	useStore.setState({
		agents: [
			{
				id: "new",
				sessionId: "server",
				runtimeBinding: params.binding,
			} as Agent,
		],
	});
	expect((await closeSpacePanes([item])).failed).toEqual([item]);
	expect(end).not.toHaveBeenCalled();
	expect(useStore.getState().layouts.saved).toEqual(layout);
});

it("pushes a persisted close to the other window before it can save its old Dockview", async () => {
	const api = createDockview(document.createElement("div"), {
		createComponent: () => ({
			element: document.createElement("div"),
			init() {},
		}),
	});
	api.layout(800, 500);
	api.addPanel({ id: "kept", component: "git" });
	api.addPanel({ id: "close", component: "browser" });
	useStore.setState({ layouts: { other: api.toJSON() } });
	const messages: Promise<void>[] = [];
	const off = onLayoutPush(({ desktopIds }) => {
		if (desktopIds.includes("other"))
			messages.push(
				projectPushedLayout(
					async () => {},
					() => {
						api.fromJSON(
							useStore.getState().layouts.other as ReturnType<
								typeof api.toJSON
							>,
						);
						return true;
					},
					(run) => run(),
				),
			);
	});
	try {
		localStorage.removeItem("agent-ide-layout-push");
		expect(
			(
				await closeSpacePanes([
					{
						desktopId: "other",
						panelId: "close",
						kind: "tool",
						component: "browser",
					},
				])
			).failed,
		).toEqual([]);
		const key = "agent-ide-layout-push";
		window.dispatchEvent(
			new StorageEvent("storage", { key, newValue: localStorage.getItem(key) }),
		);
		await Promise.all(messages);
		expect(api.panels.map((p) => p.id)).toEqual(["kept"]);
		useStore.getState().saveLayout("other", api.toJSON());
		expect(useStore.getState().layouts.other).not.toHaveProperty(
			"panels.close",
		);
	} finally {
		off();
		api.dispose();
	}
});
