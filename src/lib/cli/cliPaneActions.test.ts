import { beforeEach, describe, expect, it, vi } from "vitest";
import {
	type CliPaneActionDependencies,
	dispatchCliPaneActionRequest,
} from "@/lib/cli/cliPaneActions";
import { registerPaneActions } from "@/lib/workspace/pane/paneActionRegistry";
import { definePaneAction } from "@/lib/workspace/pane/paneAction";

vi.mock("./cliPaneDiagnostics", () => ({
	readCliPaneDiagnostics: (paneId: string) => ({ inspectedPaneId: paneId }),
}));

const wakePaneSpace = vi.hoisted(() => vi.fn((_paneId: string) => false));
vi.mock("@/lib/workspace/desktop/wakePaneSpace", () => ({ wakePaneSpace }));
// As the real one does for a pane that no Space has.
const resolvePaneById = vi.hoisted(() =>
	vi.fn(async (paneId: string, _mayMount: unknown): Promise<unknown> => {
		const { PaneCommandError } = await import("@/lib/workspace/pane/paneCommandError");
		throw new PaneCommandError("pane_not_found", `pane ${paneId} was not found`);
	}),
);
vi.mock("@/lib/workspace/dock", () => ({ resolvePaneById }));
const thisWindowShows = vi.hoisted(() => vi.fn(() => true));
vi.mock("@/lib/workspace/window/spaceWindow", () => ({ thisWindowShows }));

function dependencies(
	overrides: Partial<CliPaneActionDependencies> = {},
): CliPaneActionDependencies & {
	complete: ReturnType<typeof vi.fn>;
	claim: ReturnType<typeof vi.fn>;
} {
	return {
		claim: vi.fn().mockResolvedValue(true),
		complete: vi.fn().mockResolvedValue(undefined),
		isFallbackWindow: () => true,
		delay: () => Promise.resolve(),
		...overrides,
	} as never;
}

let unregister: (() => void) | undefined;

beforeEach(() => {
	unregister?.();
	unregister = undefined;
});

describe("dispatchCliPaneActionRequest", () => {
	it("marks an unmounted action as not started and describes recovery with a new key", async () => {
		const deps = dependencies();
		await dispatchCliPaneActionRequest(
			{
				reqId: "not-mounted-action",
				action: "pane.act",
				params: { targetPanelId: "mobile:missing", actionId: "mobile.install" },
			},
			deps,
		);
		const [, payload] = deps.complete.mock.calls[0];
		expect(payload).toMatchObject({
			ok: false,
			error: {
				code: "pane_not_found",
				execution: "not_started",
				retryable: false,
			},
		});
		expect(payload.error.nextAction).toContain("new idempotency key");
		expect(payload.error.nextAction).toContain("pane state");
	});
	it("delivers action arguments and preserves the public domain result in the HTTP completion", async () => {
		const applied = { outcome: "applied" as const, value: { conversationId: "original", selectionRevision: 13 } };
		const run = vi.fn(async () => applied);
		unregister = registerPaneActions({ owner: {}, paneId: "agent:parameterized", status: "attached", actions: {
			"settings.effort": definePaneAction({ description: "Effort", parameters: { value: { type: "string", required: true } } }, run),
		} });
		const deps = dependencies();
		await dispatchCliPaneActionRequest({ reqId: "parameter-request", action: "pane.act", params: {
			targetPanelId: "agent:parameterized", actionId: "settings.effort", arguments: { value: "high" },
		} }, deps);
		expect(run).toHaveBeenCalledWith({ value: "high" });
		expect(deps.complete).toHaveBeenCalledWith("parameter-request", { ok: true, pane: {
			paneId: "agent:parameterized", invoked: "settings.effort", status: "attached", result: applied,
		} }, "pane.act");
	});
	it.each(["pane.state", "pane.act"])("wakes a pane whose Space rests before %s", async (action) => {
		const reconnect = vi.fn(async () => {});
		const rested = registerPaneActions({ owner: {}, paneId: "term:rests", status: "detached", actions: {} });
		let attached: (() => void) | undefined;
		let waits = 0;
		wakePaneSpace.mockReturnValueOnce(true);
		const deps = dependencies({
			delay: async () => {
				// The first wait leaves the request to another window.
				if (++waits === 3) {
					attached = registerPaneActions({ owner: {}, paneId: "term:rests", status: "attached", actions: { reconnect } });
				}
			},
		});
		await dispatchCliPaneActionRequest(
			{ reqId: "wake", action, params: { targetPanelId: "term:rests", actionId: "reconnect" } },
			deps,
		);
		rested();
		attached?.();
		expect(wakePaneSpace).toHaveBeenLastCalledWith("term:rests");
		expect(deps.complete.mock.calls[0]?.[1]).toMatchObject({ ok: true, pane: { status: "attached" } });
		expect(reconnect).toHaveBeenCalledTimes(action === "pane.act" ? 1 : 0);
	});
	it.each(["pane.state", "pane.act"])("opens the Space of a pane no window has mounted before %s", async (action) => {
		const reconnect = vi.fn(async () => {});
		const claimsAtMount: number[] = [];
		const deps = dependencies();
		wakePaneSpace.mockClear();
		resolvePaneById.mockImplementationOnce(async () => {
			claimsAtMount.push(deps.claim.mock.calls.length);
			unregister = registerPaneActions({ owner: {}, paneId: "term:cold", status: "detached", actions: { reconnect } });
		});
		await dispatchCliPaneActionRequest(
			{ reqId: "cold", action, params: { targetPanelId: "term:cold", actionId: "reconnect" } },
			deps,
		);
		expect(claimsAtMount).toEqual([1]);
		expect(deps.claim).toHaveBeenCalledOnce();
		// A popout Space stays with its own window.
		expect(resolvePaneById).toHaveBeenLastCalledWith("term:cold", thisWindowShows);
		expect(wakePaneSpace).not.toHaveBeenCalled();
		expect(deps.complete.mock.calls[0]?.[1]).toMatchObject({ ok: true, pane: { paneId: "term:cold" } });
		expect(reconnect).toHaveBeenCalledTimes(action === "pane.act" ? 1 : 0);
	});
	it("waits for an action that a pane of an opened Space offers only once it connected", async () => {
		const resume = vi.fn(async () => {});
		const deps = dependencies({
			delay: async () => {
				if (!paneMounted) return;
				unregister?.();
				unregister = registerPaneActions({ owner: {}, paneId: "term:connects", status: "attach_failed", error: "gone", actions: { resume } });
			},
		});
		let paneMounted = false;
		resolvePaneById.mockImplementationOnce(async () => {
			unregister = registerPaneActions({ owner: {}, paneId: "term:connects", status: "connecting", actions: {} });
			paneMounted = true;
			return undefined;
		});
		await dispatchCliPaneActionRequest(
			{ reqId: "connects", action: "pane.act", params: { targetPanelId: "term:connects", actionId: "resume" } },
			deps,
		);
		expect(resume).toHaveBeenCalledOnce();
		expect(deps.complete.mock.calls[0]?.[1]).toMatchObject({ ok: true });
	});
	it("opens nothing for a request another window answered", async () => {
		resolvePaneById.mockClear();
		const deps = dependencies({ claim: vi.fn().mockResolvedValue(false) });
		await dispatchCliPaneActionRequest(
			{ reqId: "taken", action: "pane.state", params: { targetPanelId: "term:elsewhere" } },
			deps,
		);
		expect(resolvePaneById).not.toHaveBeenCalled();
		expect(deps.complete).not.toHaveBeenCalled();
	});
	it.each(["pane.state", "pane.act"])("answers %s when opening the Space fails", async (action) => {
		resolvePaneById.mockRejectedValueOnce(new Error("the layout can't be read"));
		const deps = dependencies();
		const params = { targetPanelId: "term:broken", actionId: "terminal.input" };
		expect(await dispatchCliPaneActionRequest({ reqId: "broken", action, params }, deps)).toBe(true);
		expect(deps.complete).toHaveBeenCalledOnce();
		expect(deps.complete.mock.calls[0]?.[1]).toMatchObject({
			ok: false,
			error: {
				code: "pane_open_failed",
				message: "the layout can't be read",
				retryable: false,
				...(action === "pane.act" ? { execution: "not_started" } : {}),
			},
		});
	});
	it("says so when the opened Space never shows the pane", async () => {
		resolvePaneById.mockResolvedValueOnce(undefined);
		const deps = dependencies();
		await dispatchCliPaneActionRequest(
			{ reqId: "never", action: "pane.state", params: { targetPanelId: "term:never" } },
			deps,
		);
		expect(deps.complete.mock.calls[0]?.[1]).toMatchObject({ ok: false, error: { code: "pane_not_found" } });
	});
	it("wakes nothing for an action the pane offers without its terminal", async () => {
		const input = vi.fn(async () => undefined);
		wakePaneSpace.mockClear();
		unregister = registerPaneActions({ owner: {}, paneId: "term:rests", status: "detached", actions: { "terminal.input": input } });
		const deps = dependencies();
		await dispatchCliPaneActionRequest(
			{ reqId: "types", action: "pane.act", params: { targetPanelId: "term:rests", actionId: "terminal.input" } },
			deps,
		);
		expect(input).toHaveBeenCalledOnce();
		expect(wakePaneSpace).not.toHaveBeenCalled();
		expect(deps.complete.mock.calls[0]?.[1]).toMatchObject({ ok: true });
	});
	it("answers within the server's two seconds when a woken terminal doesn't attach", async () => {
		unregister = registerPaneActions({ owner: {}, paneId: "term:slow", status: "detached", actions: {} });
		wakePaneSpace.mockReturnValueOnce(true);
		let afterClaimMs = 0;
		let claimed = false;
		const deps = dependencies({
			claim: async () => { claimed = true; return true; },
			delay: async (milliseconds) => { if (claimed) afterClaimMs += milliseconds; },
		});
		await dispatchCliPaneActionRequest(
			{ reqId: "slow", action: "pane.state", params: { targetPanelId: "term:slow" } },
			deps,
		);
		expect(afterClaimMs).toBeLessThan(2_000);
		expect(deps.complete.mock.calls[0]?.[1]).toMatchObject({ ok: true, pane: { status: "detached" } });
	});
	it("ignores unrelated actions", async () => {
		const deps = dependencies();
		await expect(
			dispatchCliPaneActionRequest(
				{ reqId: "r1", action: "spawn", params: {} },
				deps,
			),
		).resolves.toBe(false);
		expect(deps.claim).not.toHaveBeenCalled();
	});

	it("returns the mounted pane snapshot for pane.state", async () => {
		unregister = registerPaneActions({ owner: {},
			paneId: "agent:agent-1",
			status: "attach_failed",
			error: "ENOENT",
			context: "agent=agent-1",
			actions: { resume: async () => {} },
		});
		const deps = dependencies();
		await dispatchCliPaneActionRequest(
			{
				reqId: "r2",
				action: "pane.state",
				params: { targetPanelId: "agent:agent-1" },
			},
			deps,
		);
		expect(deps.complete).toHaveBeenCalledWith(
			"r2",
			{
				ok: true,
				pane: {
					paneId: "agent:agent-1",
					status: "attach_failed",
					error: "ENOENT",
					context: "agent=agent-1",
					actions: ["resume"],
					diagnostics: { inspectedPaneId: "agent:agent-1" },
				},
			},
			"pane.state",
		);
	});

	it("leaves a pane detached here to the window where its terminal is attached", async () => {
		const input = vi.fn().mockResolvedValue(undefined);
		const waits: number[] = [];
		const mount = (attached: boolean) =>
			registerPaneActions({
				owner: {},
				paneId: "agent:two-windows",
				status: attached ? "attached" : "detached",
				actions: attached ? { "terminal.input": input } : {},
			});
		const send = (isFallbackWindow: boolean, meanwhile?: () => void) => {
			const deps = dependencies({
				isFallbackWindow: () => isFallbackWindow,
				delay: async (milliseconds) => {
					waits.push(milliseconds);
					meanwhile?.();
				},
			});
			return dispatchCliPaneActionRequest(
				{
					reqId: "two-windows",
					action: "pane.act",
					params: {
						targetPanelId: "agent:two-windows",
						actionId: "terminal.input",
					},
				},
				deps,
			).then(() => deps);
		};

		// The window with the terminal claims at once, before the other's wait ends.
		unregister = mount(true);
		await send(false);
		expect(waits).toEqual([]);
		expect(input).toHaveBeenCalledTimes(1);
		unregister();

		// No other window answered: this one does, for the pane it has.
		unregister = mount(false);
		const detached = await send(false);
		expect(waits).toEqual([450]);
		expect(detached.complete.mock.calls[0][1].error.code).toBe(
			"pane_action_unavailable",
		);

		// The pane closed here while this window waited. Only the main window
		// says so, and only after the wait it owes every other window.
		waits.length = 0;
		const closed = await send(false, unregister);
		expect(waits).toEqual([450]);
		expect(closed.claim).not.toHaveBeenCalled();
		waits.length = 0;
		unregister = mount(false);
		const closedInMain = await send(true, unregister);
		expect(waits).toEqual([450, 450]);
		expect(closedInMain.complete.mock.calls[0][1].error.code).toBe(
			"pane_not_found",
		);
	});

	it("stays silent for unmounted panes on non-fallback windows", async () => {
		const deps = dependencies({ isFallbackWindow: () => false });
		await expect(
			dispatchCliPaneActionRequest(
				{
					reqId: "r3",
					action: "pane.state",
					params: { targetPanelId: "agent:missing" },
				},
				deps,
			),
		).resolves.toBe(true);
		expect(deps.claim).not.toHaveBeenCalled();
		expect(deps.complete).not.toHaveBeenCalled();
	});

	it("turns silence into a typed not-found on the fallback window", async () => {
		const deps = dependencies();
		await dispatchCliPaneActionRequest(
			{
				reqId: "r4",
				action: "pane.state",
				params: { targetPanelId: "agent:missing" },
			},
			deps,
		);
		const [, payload] = deps.complete.mock.calls[0];
		expect(payload.ok).toBe(false);
		expect(payload.error.code).toBe("pane_not_found");
		expect(payload.error.retryable).toBe(false);
		expect(payload.error.nextAction).toContain("dure spaces show <space-id>");
	});

	it("invokes the registered handler for pane.act and reports status", async () => {
		const resume = vi.fn().mockResolvedValue(undefined);
		unregister = registerPaneActions({ owner: {},
			paneId: "agent:agent-5",
			status: "attach_failed",
			actions: { resume },
		});
		const deps = dependencies();
		await dispatchCliPaneActionRequest(
			{
				reqId: "r5",
				action: "pane.act",
				params: { targetPanelId: "agent:agent-5", actionId: "resume" },
			},
			deps,
		);
		expect(resume).toHaveBeenCalledTimes(1);
		expect(deps.complete).toHaveBeenCalledWith(
			"r5",
			{
				ok: true,
				pane: {
					paneId: "agent:agent-5",
					invoked: "resume",
					status: "attach_failed",
				},
			},
			"pane.act",
		);
	});

	it("relays typed refusals from the registry for pane.act", async () => {
		unregister = registerPaneActions({ owner: {},
			paneId: "agent:agent-6",
			status: "attach_failed",
			actions: { resume: async () => {} },
		});
		const deps = dependencies();
		await dispatchCliPaneActionRequest(
			{
				reqId: "r6",
				action: "pane.act",
				params: { targetPanelId: "agent:agent-6", actionId: "explode" },
			},
			deps,
		);
		const [, payload] = deps.complete.mock.calls[0];
		expect(payload.ok).toBe(false);
		expect(payload.error.code).toBe("pane_action_unavailable");
		expect(payload.error.nextAction).toContain("resume");
	});
});
