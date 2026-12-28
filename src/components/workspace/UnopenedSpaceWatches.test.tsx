// @vitest-environment jsdom
import { act, cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ReleasedTerminalWatchRequest } from "@/lib/terminal/releasedTerminalWatch";

const mocks = vi.hoisted(() => ({
	label: "main",
	labels: vi.fn(async () => ["main"]),
	stop: vi.fn(async () => undefined),
	watch: vi.fn(),
	notifyTerminalEvent: vi.fn(async () => undefined),
}));

vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getCurrentWebviewWindow: () => ({ label: mocks.label }),
}));
vi.mock("@/lib/workspace/window/openWindows", () => ({
	tauriOpenWindows: () => ({
		own: mocks.label,
		labels: mocks.labels,
		listenChanged: async () => () => {},
	}),
}));
vi.mock("@/lib/platform/windowBroadcast", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/platform/windowBroadcast")>()),
	currentWindowLabel: () => mocks.label,
}));
vi.mock("@/lib/terminal/releasedTerminalWatch", () => ({
	watchReleasedTerminal: mocks.watch,
}));
vi.mock("@/lib/agents/agentAttentionNotifier", () => ({
	notifyTerminalEvent: mocks.notifyTerminalEvent,
}));

import { UnopenedSpaceWatches } from "@/components/workspace/UnopenedSpaceWatches";
import {
	hmuxManagedBinding,
	hmuxStandaloneBinding,
	remoteHmuxStandaloneBinding,
} from "@/lib/terminal/terminalBinding";
import {
	removeDesktopVisibilityLease,
	writeDesktopVisibilityLease,
} from "@/lib/workspace/desktop/desktopVisibilityLease";
import { useStore } from "@/store";
import type { Space } from "@/types";

const spaces: Space[] = [
	{ id: "open", name: "Open" },
	{ id: "closed", name: "Closed" },
	{ id: "own-window", name: "Own window", kind: "popout" },
];
const terminal = (id: string, binding: unknown, component = "terminal") => ({
	id,
	contentComponent: component,
	params: { sessionId: `session-${id}`, binding },
});
const local = (id: string) =>
	terminal(id, hmuxManagedBinding(`session-${id}`, "workspace"));
const layout = (...panels: { id: string }[]) => ({
	panels: Object.fromEntries(panels.map((panel) => [panel.id, panel])),
});
const watched = () =>
	mocks.watch.mock.calls.map(
		([request]) => request as ReleasedTerminalWatchRequest,
	);

beforeEach(() => {
	vi.clearAllMocks();
	mocks.label = "main";
	mocks.labels.mockResolvedValue(["main"]);
	const stored = new Map<string, string>();
	vi.stubGlobal("localStorage", {
		get length() {
			return stored.size;
		},
		key: (index: number) => [...stored.keys()][index] ?? null,
		getItem: (key: string) => stored.get(key) ?? null,
		setItem: (key: string, value: string) => void stored.set(key, value),
		removeItem: (key: string) => void stored.delete(key),
	});
	mocks.watch.mockReturnValue(mocks.stop);
	useStore.setState({
		layouts: {
			open: layout(local("a")),
			closed: layout(
				local("b"),
				terminal(
					"server",
					remoteHmuxStandaloneBinding("session-server", "workspace", "host", "nonce"),
				),
				terminal("idle", hmuxStandaloneBinding("session-idle", "workspace")),
				{ id: "agent", contentComponent: "agent", params: { agentId: "x" } } as never,
			),
			"own-window": layout(local("c")),
		},
	});
});
afterEach(() => {
	cleanup();
	vi.unstubAllGlobals();
});

it("follows the ordinary local terminals of a Space until it is mounted", () => {
	const view = render(<UnopenedSpaceWatches spaces={spaces} mounted={["open"]} />);
	expect(watched().map((request) => request.surfaceId)).toEqual([
		"window:main:desktop:closed:pane:b",
	]);

	view.rerender(
		<UnopenedSpaceWatches spaces={spaces} mounted={["open", "closed"]} />,
	);
	expect(mocks.stop).toHaveBeenCalledOnce();
	expect(mocks.watch).toHaveBeenCalledOnce();
});

it("says that a program ended there", () => {
	render(<UnopenedSpaceWatches spaces={spaces} mounted={["open"]} />);
	watched()[0].onExit({ exitCode: 1 });
	expect(mocks.notifyTerminalEvent).toHaveBeenCalledExactlyOnceWith(
		"session-b",
		"exited",
		expect.any(String),
		"terminal-ended:session-b",
	);
});

it("leaves it to the window that shows the app's alerts", async () => {
	mocks.label = "torn-out-window";
	mocks.labels.mockResolvedValue(["main", "torn-out-window"]);
	render(<UnopenedSpaceWatches spaces={spaces} mounted={["open"]} />);
	await vi.waitFor(() => expect(mocks.labels).toHaveBeenCalled());
	await act(async () => {
		await Promise.allSettled(mocks.labels.mock.results.map(({ value }) => value));
	});
	expect(mocks.watch).not.toHaveBeenCalled();
});

it("says nothing of a one-shot command that succeeded", () => {
	const { layouts } = useStore.getState();
	const command = local("b");
	useStore.setState({
		layouts: {
			...layouts,
			closed: layout({
				...command,
				params: { ...command.params, closeOnSuccess: true },
			} as never),
		},
	});
	render(<UnopenedSpaceWatches spaces={spaces} mounted={["open"]} />);
	watched()[0].onExit({ exitCode: 0 });
	expect(mocks.notifyTerminalEvent).not.toHaveBeenCalled();
	watched()[0].onExit({ exitCode: 1 });
	expect(mocks.notifyTerminalEvent).toHaveBeenCalledOnce();
});

it("leaves a Space to another window for as long as that one has it mounted", () => {
	const other = "win-popout-other";
	const heard = () =>
		window.dispatchEvent(new StorageEvent("storage", { key: null }));
	const mounts = (...mountedDesktopIds: string[]) =>
		act(() => {
			writeDesktopVisibilityLease({
				schemaVersion: 1,
				windowLabel: other,
				desktopId: "open",
				visible: true,
				mountedDesktopIds,
				updatedAtMs: Date.now(),
			});
			heard();
		});
	render(<UnopenedSpaceWatches spaces={spaces} mounted={["open"]} />);
	expect(mocks.watch).toHaveBeenCalledOnce();
	mounts("open", "closed");
	expect(mocks.stop).toHaveBeenCalledOnce();
	// It gave the Space up, as it does when it has no more room.
	mounts("open");
	expect(mocks.watch).toHaveBeenCalledTimes(2);
	mounts("open", "closed");
	expect(mocks.stop).toHaveBeenCalledTimes(2);
	act(() => {
		removeDesktopVisibilityLease(other);
		heard();
	});
	expect(mocks.watch).toHaveBeenCalledTimes(3);
});
