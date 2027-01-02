import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useStore } from "@/store";
import {
	type PaneWindowCollector,
	hasAgentDraftInWindows,
	resolveMountedPaneWindow,
	revalidateMountedPaneWindow,
} from "./mountedPaneWindow";

const native = vi.hoisted(() => ({
	mounts: vi.fn(),
	moving: new Set<string>(),
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getCurrentWebviewWindow: () => ({ label: "main" }),
	getAllWebviewWindows: vi.fn(),
}));
vi.mock("@/lib/workspace/dock/dockRegistry", () => ({
	mountedDockviewEntries: native.mounts,
	movingPanels: native.moving,
	getDockview: vi.fn(),
}));

const paneId = "agent:chat";
function sample(windowLabel: string, active = true) {
	return {
		paneId,
		windowLabel,
		windowGeneration: `${windowLabel}-generation`,
		moving: false,
		mounts: [{ paneId, desktopId: "chat-space", dockviewId: "dock-1", active }],
	};
}
function collector(
	observations: ReturnType<PaneWindowCollector["readLocal"]>[],
	missing = false,
): PaneWindowCollector {
	let listener: ((payload: unknown) => void) | undefined;
	return {
		currentWindowLabel: () => "main",
		listWindowLabels: async () => observations.map((item) => item.windowLabel),
		readLocal: () =>
			observations.find((item) => item.windowLabel === "main") ?? {
				...sample("main"),
				mounts: [],
			},
		listenResponse: async (receive) => {
			listener = receive;
			return () => {
				listener = undefined;
			};
		},
		emitRequest: async (windowLabel, request) => {
			if (!missing)
				listener?.({
					requestId: request.requestId,
					sample: observations.find((item) => item.windowLabel === windowLabel),
				});
		},
	};
}

beforeEach(() => {
	native.mounts.mockReset();
	native.moving.clear();
});
afterEach(() => {
	vi.useRealTimers();
});

it("checks the other window for unsent work even when its Chat is not mounted", async () => {
	const main = { ...sample("main"), hasDraft: false };
	const remote = { ...sample("win-100-2"), paneId: undefined, agentId: "chat", mounts: [] };
	const read = (hasDraft?: boolean) => hasAgentDraftInWindows("chat", collector([
		main, { ...remote, hasDraft },
	]));
	await expect(read(true)).resolves.toBe(true);
	await expect(read(false)).resolves.toBe(false);
	await expect(read()).resolves.toBeNull();
});

it("resolves the active mounted pane in another window without assuming main owns it", async () => {
	await expect(
		resolveMountedPaneWindow(
			paneId,
			undefined,
			collector([sample("main", false), sample("win-100-2")]),
		),
	).resolves.toEqual({
		schemaVersion: 1,
		paneId,
		desktopId: "chat-space",
		dockviewId: "dock-1",
		windowLabel: "win-100-2",
		windowGeneration: "win-100-2-generation",
	});
});
it("refuses two active owners unless the caller explicitly selects a window", async () => {
	const samples = [sample("main"), sample("win-100-2")];
	await expect(
		resolveMountedPaneWindow(paneId, undefined, collector(samples)),
	).rejects.toMatchObject({ code: "pane_ambiguous" });
	await expect(
		resolveMountedPaneWindow(paneId, "win-100-2", collector(samples)),
	).resolves.toMatchObject({ windowLabel: "win-100-2" });
});

it("reads legacy exact-pane replies with the pane ID only on the sample", async () => {
	const transport = collector([sample("win-100-2")]);
	const listen = transport.listenResponse;
	transport.listenResponse = (receive) =>
		listen((payload) => {
			const old = payload as { sample: { mounts: Array<{ paneId?: string }> } };
			for (const mount of old.sample.mounts) delete mount.paneId;
			receive(payload);
		});
	await expect(
		resolveMountedPaneWindow(paneId, undefined, transport),
	).resolves.toMatchObject({ paneId, windowLabel: "win-100-2" });
});

it.each([null, "pane:other"])(
	"does not replace explicit mount ID %j with the query ID",
	async (id) => {
		const transport = collector([sample("win-100-2")]);
		const listen = transport.listenResponse;
		transport.listenResponse = (receive) =>
			listen((payload) => {
				const packet = payload as {
					sample: { mounts: Array<{ paneId: unknown }> };
				};
				packet.sample.mounts[0].paneId = id;
				receive(payload);
			});
		await expect(
			resolveMountedPaneWindow(paneId, undefined, transport, 5),
		).rejects.toThrow("did not report");
	},
);

it("retains the parsed Agent query across asynchronous window discovery", async () => {
	const target = { agentId: "selected" };
	const transport: PaneWindowCollector = {
		currentWindowLabel: () => "main",
		listWindowLabels: async () => {
			target.agentId = "replacement";
			return [];
		},
		readLocal: (query) => {
			expect(query).toEqual({ agentId: "selected" });
			return {
				agentId: "selected",
				windowLabel: "main",
				windowGeneration: "boot",
				moving: false,
				mounts: [
					{
						paneId: "pane:slot",
						desktopId: "chat-space",
						dockviewId: "dock-1",
						active: true,
					},
				],
			};
		},
		listenResponse: async () => () => {},
		emitRequest: async () => {},
	};
	await expect(
		resolveMountedPaneWindow(target, undefined, transport),
	).resolves.toMatchObject({ paneId: "pane:slot" });
});
it("does not treat an unanswered live window as absent", async () => {
	await expect(
		resolveMountedPaneWindow(
			paneId,
			undefined,
			collector([sample("main"), sample("win-100-2")], true),
			5,
		),
	).rejects.toMatchObject({ code: "pane_not_found" });
});
it("asks again, in a long wait, until a window that was still loading answers", async () => {
	vi.useFakeTimers();
	const transport = collector([
		sample("main"),
		{ ...sample("win-100-2"), mounts: [] },
	]);
	// The other window's page listens from the third question on.
	const answer = transport.emitRequest;
	let asked = 0;
	transport.emitRequest = async (windowLabel, request) => {
		asked += 1;
		if (asked >= 3) await answer(windowLabel, request);
	};
	const owner = resolveMountedPaneWindow(paneId, undefined, transport, 30_000);
	await vi.advanceTimersByTimeAsync(2_100);
	await expect(owner).resolves.toMatchObject({ windowLabel: "main" });
	expect(asked).toBe(3);
});
it("passes over, in a long wait, a silent window that was closed", async () => {
	vi.useFakeTimers();
	const windows = [sample("main"), { ...sample("win-100-2"), mounts: [] }];
	const owner = resolveMountedPaneWindow(
		paneId,
		undefined,
		collector(windows, true),
		30_000,
	);
	await vi.advanceTimersByTimeAsync(1_500);
	windows.pop();
	// The next look, not the 28 seconds that were left.
	await vi.advanceTimersByTimeAsync(600);
	await expect(owner).resolves.toMatchObject({ windowLabel: "main" });
});
it("refuses a pane while a move is in progress", async () => {
	await expect(
		resolveMountedPaneWindow(
			paneId,
			undefined,
			collector([{ ...sample("main"), moving: true }]),
		),
	).rejects.toMatchObject({ code: "pane_changed" });
});
it("refuses an unmounted pane without writing a hidden draft", async () => {
	await expect(
		resolveMountedPaneWindow(
			paneId,
			undefined,
			collector([{ ...sample("main"), mounts: [] }]),
		),
	).rejects.toMatchObject({ code: "pane_not_found" });
});
it("revalidates the actual window generation and mounted Dockview before writing", async () => {
	useStore.setState({
		spaces: [{ id: "chat-space", name: "Chat" }],
		activeSpaceId: "chat-space",
		layouts: {
			"chat-space": {
				panels: { [paneId]: { component: "agent", params: {} } },
			},
		},
	});
	native.mounts.mockReturnValue([
		[
			"chat-space",
			{
				id: "dock-real",
				getPanel: (id: string) => (id === paneId ? { id } : undefined),
			},
		],
	]);
	// Resolve through the production local observation, including its boot generation.
	const { getAllWebviewWindows } = await import(
		"@tauri-apps/api/webviewWindow"
	);
	vi.mocked(getAllWebviewWindows).mockResolvedValue([]);
	const actual = await resolveMountedPaneWindow(paneId, "main");
	expect(() => revalidateMountedPaneWindow(actual)).not.toThrow();
	expect(() =>
		revalidateMountedPaneWindow({
			...actual,
			windowGeneration: "old-generation",
		}),
	).toThrowError(expect.objectContaining({ code: "pane_changed" }));
	native.mounts.mockReturnValue([
		[
			"chat-space",
			{ id: "replacement-dock", getPanel: () => ({ id: paneId }) },
		],
	]);
	expect(() => revalidateMountedPaneWindow(actual)).toThrowError(
		expect.objectContaining({ code: "pane_changed" }),
	);
});
