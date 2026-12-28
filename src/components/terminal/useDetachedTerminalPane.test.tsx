// @vitest-environment jsdom
import { cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const commandInput = vi.hoisted(() => vi.fn());
vi.mock("@/lib/ipc", async (importOriginal) => {
	const actual = await importOriginal<typeof import("@/lib/ipc")>();
	return { ...actual, hmux: { ...actual.hmux, commandInput } };
});

import { useDetachedTerminalPane } from "@/components/terminal/useDetachedTerminalPane";
import { WorkspaceRuntimeProvider } from "@/components/workspace/WorkspaceRuntimeContext";
import { hmuxStandaloneBinding } from "@/lib/terminal/terminalBinding";
import {
	invokePaneAction,
	preparePaneAction,
	registerPaneActions,
} from "@/lib/workspace/pane/paneActionRegistry";

const input = { text: "make test", appendEnter: true };
const typed = () => invokePaneAction("term:a", "terminal.input", input);

// In braces: Vitest runs a function that this returns, and the mock is one.
beforeEach(() => {
	commandInput.mockReset().mockResolvedValue({});
});
afterEach(cleanup);

it("types through the Host while the pane shows no terminal", async () => {
	renderHook(() =>
		useDetachedTerminalPane("term:a", "pane=term:a", hmuxStandaloneBinding("s", "w")),
	);
	expect(await typed()).toMatchObject({ ok: true, result: { outcome: "applied" } });
	expect(commandInput).toHaveBeenCalledWith(
		expect.objectContaining({
			sessionId: "s",
			workspaceId: "w",
			text: "make test",
			submit: true,
			automated: true,
		}),
	);
});

it("refuses text meant for a session the pane has left", async () => {
	const view = renderHook(
		({ session }) =>
			useDetachedTerminalPane("term:a", "pane=term:a", hmuxStandaloneBinding(session, "w")),
		{ initialProps: { session: "old" } },
	);
	const run = preparePaneAction("term:a", "terminal.input", input);
	view.rerender({ session: "new" });
	expect(await run()).toMatchObject({ ok: false, error: { code: "pane_changed" } });
	expect(commandInput).not.toHaveBeenCalled();
	expect(await typed()).toMatchObject({ ok: true });
	expect(commandInput.mock.calls[0]?.[0]).toMatchObject({ sessionId: "new" });
});

it.each(["attached", "connecting"] as const)(
	"never goes round a terminal on screen that is %s and takes no input",
	async (status) => {
		const terminal = registerPaneActions({ owner: {}, paneId: "term:a", status, actions: {} });
		renderHook(() =>
			useDetachedTerminalPane("term:a", "pane=term:a", hmuxStandaloneBinding("s", "w")),
		);
		expect(await typed()).toMatchObject({ ok: false, error: { execution: "not_started" } });
		terminal();
		expect(await typed()).toMatchObject({ ok: true });
		expect(commandInput).toHaveBeenCalledOnce();
	},
);

it("types into a pane whose terminal is mounted in a Space off screen", async () => {
	const terminal = registerPaneActions({ owner: {}, paneId: "term:a", status: "attached", actions: {} });
	renderHook(
		() => useDetachedTerminalPane("term:a", "pane=term:a", hmuxStandaloneBinding("s", "w")),
		{
			wrapper: ({ children }) => (
				<WorkspaceRuntimeProvider
					desktopId="space-a"
					active={false}
					presentationRoleStore={{} as never}
					commitLayout={() => true}
				>
					{children}
				</WorkspaceRuntimeProvider>
			),
		},
	);
	expect(await typed()).toMatchObject({ ok: true });
	terminal();
	expect(await typed()).toMatchObject({ ok: true });
	expect(commandInput).toHaveBeenCalledTimes(2);
});

it("takes nothing while its owner says so", async () => {
	renderHook(() =>
		useDetachedTerminalPane("term:a", "pane=term:a", hmuxStandaloneBinding("s", "w"), true),
	);
	expect(await typed()).toMatchObject({ ok: false, error: { execution: "not_started" } });
});

it("says when the Host refused and nothing was written", async () => {
	commandInput.mockRejectedValue({
		code: "hmux_session_exited",
		message: "The session has ended",
		deliveryState: "not_written",
	});
	renderHook(() =>
		useDetachedTerminalPane("term:a", "pane=term:a", hmuxStandaloneBinding("s", "w")),
	);
	expect(await typed()).toMatchObject({ ok: true, result: { outcome: "refused" } });
	commandInput.mockRejectedValue(new Error("connection lost"));
	expect(await typed()).toMatchObject({
		result: { outcome: "failed", error: { code: "terminal_input_unconfirmed" } },
	});
});

it("leaves the input to a terminal that takes it, whoever came first", async () => {
	const live = vi.fn(async () => undefined);
	const mountTerminal = () =>
		registerPaneActions({ owner: {}, paneId: "term:a", status: "attached", actions: { "terminal.input": live } });
	const before = mountTerminal();
	renderHook(() =>
		useDetachedTerminalPane("term:a", "pane=term:a", hmuxStandaloneBinding("s", "w")),
	);
	expect(await invokePaneAction("term:a", "terminal.input")).toMatchObject({ ok: true });
	before();
	const after = mountTerminal();
	expect(await invokePaneAction("term:a", "terminal.input")).toMatchObject({ ok: true });
	after();
	expect(live).toHaveBeenCalledTimes(2);
	expect(commandInput).not.toHaveBeenCalled();
});
