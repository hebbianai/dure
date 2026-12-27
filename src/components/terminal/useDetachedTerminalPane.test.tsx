// @vitest-environment jsdom
import { cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const commandInput = vi.hoisted(() => vi.fn());
vi.mock("@/lib/ipc", async (importOriginal) => {
	const actual = await importOriginal<typeof import("@/lib/ipc")>();
	return { ...actual, hmux: { ...actual.hmux, commandInput } };
});

import { useDetachedTerminalPane } from "@/components/terminal/useDetachedTerminalPane";
import { hmuxStandaloneBinding } from "@/lib/terminal/terminalBinding";
import {
	invokePaneAction,
	registerPaneActions,
} from "@/lib/workspace/pane/paneActionRegistry";

const input = { text: "make test", appendEnter: true };
const typed = () => invokePaneAction("term:a", "terminal.input", input);

beforeEach(() => commandInput.mockReset().mockResolvedValue({}));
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
		}),
	);
});

it("types into the session the pane shows now", async () => {
	const view = renderHook(
		({ session }) =>
			useDetachedTerminalPane("term:a", "pane=term:a", hmuxStandaloneBinding(session, "w")),
		{ initialProps: { session: "old" } },
	);
	view.rerender({ session: "new" });
	await typed();
	expect(commandInput).toHaveBeenCalledOnce();
	expect(commandInput.mock.calls[0]?.[0]).toMatchObject({ sessionId: "new" });
});

it("leaves the input to a terminal that takes it, whoever came first", async () => {
	const live = vi.fn(async () => undefined);
	const mountTerminal = () =>
		registerPaneActions({ owner: {}, paneId: "term:a", actions: { "terminal.input": live } });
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
