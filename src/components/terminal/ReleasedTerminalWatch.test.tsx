// @vitest-environment jsdom
import { act, cleanup, render, screen } from "@testing-library/react";
import type { ComponentProps } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ReleasedTerminalWatchRequest } from "@/lib/terminal/releasedTerminalWatch";

const mocks = vi.hoisted(() => ({
	stop: vi.fn(async () => undefined),
	closing: vi.fn((_request: { retire(): Promise<void>; resume(): void }) => () => {}),
	watch: vi.fn(),
	notify: vi.fn(async () => undefined),
}));

vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getCurrentWebviewWindow: () => ({ label: "main" }),
}));
vi.mock("@/lib/terminal/releasedTerminalWatch", () => ({
	watchReleasedTerminal: mocks.watch,
}));
vi.mock("@/lib/terminal/structuredPaneCloseLifetime", () => ({
	observeStructuredPaneClose: mocks.closing,
}));
vi.mock("@/lib/settings/notify", () => ({ systemNotify: mocks.notify }));
vi.mock("@/components/terminal/structured/StructuredTerminalView", () => ({
	StructuredTerminalView: () => <div data-testid="terminal" />,
}));

import { TerminalView } from "@/components/terminal/TerminalView";
import { WorkspaceRuntimeProvider } from "@/components/workspace/WorkspaceRuntimeContext";
import { getHmuxPaneHealth } from "@/lib/terminal/hmuxPaneHealthStore";
import { hmuxStandaloneBinding } from "@/lib/terminal/terminalBinding";
import { useStore } from "@/store";

const roles = {
	subscribeRole: () => () => {},
	role: () => "foreground" as const,
	setHovered: () => {},
} as never;
const paneApi = {
	id: "pane-a",
	isVisible: true,
	onDidVisibilityChange: () => ({ dispose() {} }),
} as unknown as ComponentProps<typeof TerminalView>["paneApi"];

const pane = (frozen: boolean, free = true) => (
	<WorkspaceRuntimeProvider
		desktopId="space-a"
		active={!frozen}
		frozen={frozen}
		presentationRoleStore={roles}
		commitLayout={() => true}
	>
		<TerminalView
			sessionId="session-a"
			kind="pty"
			// A new object each time, as a layout replay makes one.
			binding={hmuxStandaloneBinding("session-a", "workspace-a")}
			paneApi={paneApi}
			alertsWhileReleased={free}
		/>
	</WorkspaceRuntimeProvider>
);

const request = () =>
	mocks.watch.mock.calls[0]?.[0] as ReleasedTerminalWatchRequest;

beforeEach(() => {
	vi.clearAllMocks();
	mocks.watch.mockReturnValue(mocks.stop);
	useStore.setState({ sessionAgent: {}, sessionCwd: {}, agents: [] });
});
afterEach(cleanup);

it("has a free terminal shown or watched, never both", () => {
	const view = render(pane(false));
	expect(screen.getByTestId("terminal")).toBeTruthy();
	expect(mocks.watch).not.toHaveBeenCalled();

	view.rerender(pane(true));
	view.rerender(pane(true));
	expect(screen.queryByTestId("terminal")).toBeNull();
	expect(mocks.watch).toHaveBeenCalledOnce();

	view.rerender(pane(false));
	expect(mocks.stop).toHaveBeenCalledOnce();
	expect(screen.getByTestId("terminal")).toBeTruthy();
});

it.each([true, false])(
	"watches a free terminal while the window is hidden (free: %s)",
	(free) => {
		let visibility: DocumentVisibilityState = "visible";
		const read = vi
			.spyOn(document, "visibilityState", "get")
			.mockImplementation(() => visibility);
		const turn = (next: DocumentVisibilityState) =>
			act(() => {
				visibility = next;
				document.dispatchEvent(new Event("visibilitychange"));
			});
		render(pane(false, free));
		turn("hidden");
		expect(screen.queryByTestId("terminal")).toBeNull();
		expect(mocks.watch).toHaveBeenCalledTimes(free ? 1 : 0);
		if (free) {
			expect(request().surfaceId).toBe("window:main:desktop:space-a:pane:pane-a");
			act(() => request().onExit({ exitCode: 3 }));
			expect(getHmuxPaneHealth("space-a:pane-a")?.state).toBe("ended");
		}
		turn("visible");
		expect(mocks.stop).toHaveBeenCalledTimes(free ? 1 : 0);
		expect(screen.getByTestId("terminal")).toBeTruthy();
		read.mockRestore();
	},
);

it("stands on the pane's own surface, under the title the terminal has", () => {
	render(pane(true));
	expect(request().surfaceId).toBe("window:main:desktop:space-a:pane:pane-a");
	request().onTitle("deploy");
	expect(useStore.getState().sessionTitle["session-a"]).toBe("deploy");
});

it("says in the pane's header and tab that the terminal ended", () => {
	render(pane(true));
	request().onExit({ exitCode: 3 });
	expect(getHmuxPaneHealth("space-a:pane-a")?.state).toBe("ended");
});

it("lets go before the pane closes, and watches again if it stays", async () => {
	render(pane(true));
	const close = mocks.closing.mock.calls[0]?.[0];
	await close?.retire();
	expect(mocks.stop).toHaveBeenCalledOnce();
	close?.resume();
	expect(mocks.watch).toHaveBeenCalledTimes(2);
});

it("watches no terminal that something else follows", () => {
	render(pane(true, false));
	expect(mocks.watch).not.toHaveBeenCalled();
});

it("alerts when the program rings or notifies", () => {
	render(pane(true));
	request().onEvent({ eventId: 1n, event: { case: "bell", value: {} } } as never);
	expect(mocks.notify).toHaveBeenCalledOnce();
	request().onEvent({
		eventId: 2n,
		event: { case: "notification", value: { title: "Build", body: "Approve?" } },
	} as never);
	expect(mocks.notify).toHaveBeenLastCalledWith("Build", "Approve?", {
		eventId: "terminal:session-a:2",
	});
});

it("keeps the folder and the agent CLI found in it current", () => {
	render(pane(true));
	act(() => {
		request().onFact(
			{ kind: "agent_identity", identity: { terminalEpoch: "e", agent: "claude" } } as never,
			"e",
		);
		request().onFact(
			{ kind: "working_directory", workingDirectory: { terminalEpoch: "e", path: "/work" } } as never,
			"e",
		);
	});
	expect(useStore.getState().sessionAgent["session-a"]).toBe("claude");
	expect(useStore.getState().sessionCwd["session-a"]).toBe("/work");
});
