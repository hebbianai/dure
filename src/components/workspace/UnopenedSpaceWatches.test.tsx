// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ReleasedTerminalWatchRequest } from "@/lib/terminal/releasedTerminalWatch";

const mocks = vi.hoisted(() => ({
	label: "main",
	labels: ["main"],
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
		labels: async () => mocks.labels,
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
	hmuxStandaloneBinding,
	remoteHmuxStandaloneBinding,
} from "@/lib/terminal/terminalBinding";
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
	terminal(id, hmuxStandaloneBinding(`session-${id}`, "workspace"));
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
	mocks.labels = ["main"];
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
				{ id: "agent", contentComponent: "agent", params: { agentId: "x" } } as never,
			),
			"own-window": layout(local("c")),
		},
	});
});
afterEach(cleanup);

it("follows the local free terminals of a Space until it is mounted", () => {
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
	mocks.labels = ["main", "torn-out-window"];
	render(<UnopenedSpaceWatches spaces={spaces} mounted={["open"]} />);
	await vi.waitFor(() => undefined);
	expect(mocks.watch).not.toHaveBeenCalled();
});
