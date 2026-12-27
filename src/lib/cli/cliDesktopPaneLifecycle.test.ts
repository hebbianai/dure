import { describe, expect, it, vi } from "vitest";
import {
	type CliDesktopPaneDependencies,
	dispatchCliDesktopPaneRequest,
} from "@/lib/cli/cliDesktopPaneLifecycle";
import { spaceWindowOpeningError } from "@/lib/workspace/pane/paneCommandError";

function dependencies(
	overrides: Partial<CliDesktopPaneDependencies> = {},
): CliDesktopPaneDependencies {
	return {
		routeToSpaceOwner: vi.fn(async () => ({ kind: "local" as const })),
		claim: vi.fn(async () => true),
		complete: vi.fn(async () => undefined),
		closePanel: vi.fn(async () => null),
		publishedPaneBinding: vi.fn(() => null),
		movePanel: vi.fn(async (panelId, fromSpaceId, spaceId) => ({
			panelId,
			fromSpaceId,
			spaceId,
			moved: true,
		})),
		showSpace: vi.fn(async () => undefined),
		openMobile: vi.fn(async () => ({ panelId: "mobile-pane", reused: true })),
		openFile: vi.fn(async (_spaceId, path) => ({
			panelId: "file-pane",
			file: { source: "local", path },
			mounted: true,
		})),
		ownsFilePresentation: vi.fn(() => true),
		presentFile: vi.fn(async (path, presenterSessionId) => ({
			label: "win-presentation",
			file: { source: "local", path },
			reused: false,
			...(presenterSessionId
				? { presenter: { agentId: "agent-1", name: "Reviewer" } }
				: {}),
		})),
		addSpace: vi.fn(() => "desktop-new"),
		waitForSpace: vi.fn(async () => ({})),
		removeSpace: vi.fn(),
		spaceName: vi.fn(() => "Build"),
		...overrides,
	};
}

describe("dispatchCliDesktopPaneRequest", () => {
	it("routes local file opening before claiming and calls only the file owner", async () => {
		const request = {
			reqId: "file",
			action: "pane.open",
			params: { tool: "file", path: "/reports/a b.md", spaceId: "review" },
		};
		const forwarded = dependencies({
			routeToSpaceOwner: vi.fn(async () => ({ kind: "elsewhere" as const })),
		});
		await dispatchCliDesktopPaneRequest(request, forwarded);
		expect(forwarded.claim).not.toHaveBeenCalled();
		expect(forwarded.openFile).not.toHaveBeenCalled();
		const owner = dependencies();
		await dispatchCliDesktopPaneRequest(request, owner);
		expect(owner.openFile).toHaveBeenCalledWith("review", "/reports/a b.md");
		expect(owner.openMobile).not.toHaveBeenCalled();
		expect(owner.complete).toHaveBeenCalledWith(
			"file",
			expect.objectContaining({
				ok: true,
				pane: expect.objectContaining({
					spaceId: "review",
					panelId: "file-pane",
					mounted: true,
				}),
			}),
			"pane.open",
		);
	});

	it("answers a file opening with the reason its Space was not reached", async () => {
		const deps = dependencies({
			routeToSpaceOwner: vi.fn(async () => {
				throw spaceWindowOpeningError("review");
			}),
		});
		await dispatchCliDesktopPaneRequest(
			{
				reqId: "opening",
				action: "pane.open",
				params: { tool: "file", path: "/reports/a.md", spaceId: "review" },
			},
			deps,
		);
		expect(deps.openFile).not.toHaveBeenCalled();
		expect(deps.complete).toHaveBeenCalledExactlyOnceWith(
			"opening",
			{
				ok: false,
				error: {
					code: "pane_not_found",
					message:
						"Space review is still opening in its own window; run the command again",
				},
			},
			"pane.open",
		);
	});

	it.each([
		{ path: "relative.md" },
		{ path: "file:///reports/a.html" },
		{ path: "https://example.com/a.md" },
		{ source: "ssh" },
		{ hostId: "remote" },
		{ sessionId: "remote-session" },
		{ path: "" },
	])(
		"refuses non-local file coordinates before routing: %j",
		async (invalid) => {
			const deps = dependencies();
			await dispatchCliDesktopPaneRequest(
				{
					reqId: "invalid-file",
					action: "pane.open",
					params: {
						tool: "file",
						spaceId: "review",
						path: "/reports/a.md",
						...invalid,
					},
				},
				deps,
			);
			expect(deps.routeToSpaceOwner).not.toHaveBeenCalled();
			expect(deps.openFile).not.toHaveBeenCalled();
			expect(deps.complete).toHaveBeenCalledWith(
				"invalid-file",
				expect.objectContaining({
					ok: false,
					error: expect.objectContaining({ code: "invalid_request" }),
				}),
				"pane.open",
			);
		},
	);

	it("presents a window file from the owning window without routing to a Space", async () => {
		const request = {
			reqId: "present",
			action: "pane.open",
			params: {
				tool: "file",
				placement: "window",
				path: "/recordings/demo run.mp4",
				presenterSessionId: "session-1",
			},
		};
		const other = dependencies({ ownsFilePresentation: vi.fn(() => false) });
		await dispatchCliDesktopPaneRequest(request, other);
		expect(other.claim).not.toHaveBeenCalled();
		expect(other.presentFile).not.toHaveBeenCalled();
		expect(other.complete).not.toHaveBeenCalled();

		const owner = dependencies();
		await dispatchCliDesktopPaneRequest(request, owner);
		expect(owner.routeToSpaceOwner).not.toHaveBeenCalled();
		expect(owner.openFile).not.toHaveBeenCalled();
		expect(owner.presentFile).toHaveBeenCalledWith(
			"/recordings/demo run.mp4",
			"session-1",
		);
		expect(owner.complete).toHaveBeenCalledWith(
			"present",
			{
				ok: true,
				window: {
					label: "win-presentation",
					file: { source: "local", path: "/recordings/demo run.mp4" },
					reused: false,
					presenter: { agentId: "agent-1", name: "Reviewer" },
				},
			},
			"pane.open",
		);
	});

	it("does not present when another window claimed the request first", async () => {
		const deps = dependencies({ claim: vi.fn(async () => false) });
		await dispatchCliDesktopPaneRequest(
			{
				reqId: "present",
				action: "pane.open",
				params: { tool: "file", placement: "window", path: "/a.png" },
			},
			deps,
		);
		expect(deps.presentFile).not.toHaveBeenCalled();
		expect(deps.complete).not.toHaveBeenCalled();
	});

	it.each([
		{ tool: "mobile" },
		{ spaceId: "review" },
		{ desktopId: "review" },
		{ path: "relative.png" },
		{ path: "https://example.com/a.png" },
		{ source: "ssh" },
		{ hostId: "remote" },
		{ sessionId: "remote-session" },
		{ presenterSessionId: "" },
		{ presenterSessionId: "bad\nid" },
		{ presenterSessionId: 7 },
	])("refuses an invalid window presentation before presenting: %j", async (invalid) => {
		const deps = dependencies();
		await dispatchCliDesktopPaneRequest(
			{
				reqId: "invalid-present",
				action: "pane.open",
				params: { tool: "file", placement: "window", path: "/a.png", ...invalid },
			},
			deps,
		);
		expect(deps.presentFile).not.toHaveBeenCalled();
		expect(deps.openFile).not.toHaveBeenCalled();
		expect(deps.complete).toHaveBeenCalledWith(
			"invalid-present",
			{
				ok: false,
				error: expect.objectContaining({ code: "invalid_request" }),
			},
			"pane.open",
		);
	});

	it("refuses an unknown placement and reports a presentation failure", async () => {
		const unknown = dependencies();
		await dispatchCliDesktopPaneRequest(
			{
				reqId: "tab",
				action: "pane.open",
				params: { tool: "file", placement: "tab", path: "/a.md", spaceId: "review" },
			},
			unknown,
		);
		expect(unknown.openFile).not.toHaveBeenCalled();
		expect(unknown.complete).toHaveBeenCalledWith(
			"tab",
			{ ok: false, error: expect.objectContaining({ code: "invalid_request" }) },
			"pane.open",
		);
		const failed = dependencies({
			presentFile: vi.fn(async () => {
				throw new Error("window creation failed");
			}),
		});
		await dispatchCliDesktopPaneRequest(
			{
				reqId: "present",
				action: "pane.open",
				params: { tool: "file", placement: "window", path: "/a.md" },
			},
			failed,
		);
		expect(failed.complete).toHaveBeenCalledWith(
			"present",
			{
				ok: false,
				error: {
					code: "file_presentation_failed",
					message: "window creation failed",
				},
			},
			"pane.open",
		);
	});

	it("does not open an unclaimed file and returns the opener's failure", async () => {
		const request = {
			reqId: "file",
			action: "pane.open",
			params: { tool: "file", path: "/reports/a.md", spaceId: "review" },
		};
		const unclaimed = dependencies({ claim: vi.fn(async () => false) });
		await dispatchCliDesktopPaneRequest(request, unclaimed);
		expect(unclaimed.openFile).not.toHaveBeenCalled();
		expect(unclaimed.complete).not.toHaveBeenCalled();
		const failed = dependencies({
			openFile: vi.fn(async () => {
				throw Object.assign(new Error("Space absent"), {
					code: "space_not_found",
				});
			}),
		});
		await dispatchCliDesktopPaneRequest(request, failed);
		expect(failed.complete).toHaveBeenCalledWith(
			"file",
			{
				ok: false,
				error: { code: "space_not_found", message: "Space absent" },
			},
			"pane.open",
		);
	});

	it("preserves the selected Space for explicit background creation", async () => {
		let selected = "working";
		const deps = dependencies({
			addSpace: (_name, select) => {
				if (select !== false) selected = "desktop-new";
				return "desktop-new";
			},
		});
		await dispatchCliDesktopPaneRequest(
			{
				reqId: "background",
				action: "space.create",
				params: { select: false },
			},
			deps,
		);
		expect(selected).toBe("working");
		expect(deps.waitForSpace).not.toHaveBeenCalled();
	});
	it("routes moves before claiming and passes exact source and destination identities", async () => {
		const request = {
			reqId: "move",
			action: "pane.move",
			params: {
				targetPanelId: " pane ",
				fromSpaceId: " source ",
				spaceId: " target ",
			},
		};
		const forwarded = dependencies({
			routeToSpaceOwner: vi.fn(async () => ({ kind: "elsewhere" as const })),
		});
		await dispatchCliDesktopPaneRequest(request, forwarded);
		expect(forwarded.claim).not.toHaveBeenCalled();
		expect(forwarded.movePanel).not.toHaveBeenCalled();
		expect(forwarded.showSpace).not.toHaveBeenCalled();
		const owner = dependencies();
		await dispatchCliDesktopPaneRequest(request, owner);
		expect(owner.movePanel).toHaveBeenCalledWith("pane", "source", "target");
		expect(owner.complete).toHaveBeenCalledWith(
			"move",
			{
				ok: true,
				pane: {
					panelId: "pane",
					fromSpaceId: "source",
					spaceId: "target",
					desktopId: "target",
					moved: true,
				},
			},
			"pane.move",
		);
	});
	// The pane is in the Space after either answer: moved there, or there already.
	it.each([true, false])(
		"shows the Space a pane went to before it answers (moved: %s)",
		async (moved) => {
			const order: string[] = [];
			const deps = dependencies({
				movePanel: vi.fn(async (panelId, fromSpaceId, spaceId) => {
					order.push("moved");
					return { panelId, fromSpaceId, spaceId, moved };
				}),
				// A window of its own that was closed opens; one that is late
				// answers nothing, and the move is made either way.
				showSpace: vi.fn(async () => {
					await new Promise((resolve) => setTimeout(resolve));
					order.push("shown");
					return undefined;
				}),
				complete: vi.fn(async () => {
					order.push("answered");
				}),
			});
			await dispatchCliDesktopPaneRequest(
				{
					reqId: "move",
					action: "pane.move",
					params: {
						targetPanelId: "pane",
						fromSpaceId: "source",
						spaceId: "target",
					},
				},
				deps,
			);
			expect(deps.showSpace).toHaveBeenCalledExactlyOnceWith("target");
			expect(order).toEqual(["moved", "shown", "answered"]);
			expect(deps.complete).toHaveBeenCalledWith(
				"move",
				expect.objectContaining({
					ok: true,
					pane: expect.objectContaining({ moved, spaceId: "target" }),
				}),
				"pane.move",
			);
		},
	);
	it("answers a move that was made also when the Space's window could not open", async () => {
		const deps = dependencies({
			showSpace: vi.fn(async () => {
				throw new Error("no window could be opened");
			}),
		});
		await dispatchCliDesktopPaneRequest(
			{
				reqId: "move",
				action: "pane.move",
				params: {
					targetPanelId: "pane",
					fromSpaceId: "source",
					spaceId: "target",
				},
			},
			deps,
		);
		expect(deps.showSpace).toHaveBeenCalledExactlyOnceWith("target");
		expect(deps.complete).toHaveBeenCalledWith(
			"move",
			expect.objectContaining({
				ok: true,
				pane: expect.objectContaining({ moved: true, spaceId: "target" }),
			}),
			"pane.move",
		);
	});
	it("shows no Space for a move that failed", async () => {
		const deps = dependencies({
			movePanel: vi.fn(async () => {
				throw new Error("the pane is gone");
			}),
		});
		await dispatchCliDesktopPaneRequest(
			{
				reqId: "move",
				action: "pane.move",
				params: {
					targetPanelId: "pane",
					fromSpaceId: "source",
					spaceId: "target",
				},
			},
			deps,
		);
		expect(deps.showSpace).not.toHaveBeenCalled();
		expect(deps.complete).toHaveBeenCalledWith(
			"move",
			{
				ok: false,
				error: { code: "pane_move_failed", message: "the pane is gone" },
			},
			"pane.move",
		);
	});
	it("makes no move and shows no Space when another window took the request", async () => {
		const deps = dependencies({ claim: vi.fn(async () => false) });
		await dispatchCliDesktopPaneRequest(
			{
				reqId: "move",
				action: "pane.move",
				params: {
					targetPanelId: "pane",
					fromSpaceId: "source",
					spaceId: "target",
				},
			},
			deps,
		);
		expect(deps.claim).toHaveBeenCalledExactlyOnceWith("move");
		expect(deps.movePanel).not.toHaveBeenCalled();
		expect(deps.showSpace).not.toHaveBeenCalled();
		expect(deps.complete).not.toHaveBeenCalled();
	});
	it.each([
		{},
		{ targetPanelId: "pane", spaceId: "target" },
		{ targetPanelId: "pane", fromSpaceId: "source" },
	])(
		"refuses incomplete move identities before mutation: %o",
		async (params) => {
			const deps = dependencies();
			await dispatchCliDesktopPaneRequest(
				{ reqId: "invalid", action: "pane.move", params },
				deps,
			);
			expect(deps.movePanel).not.toHaveBeenCalled();
			expect(deps.complete).toHaveBeenCalledWith(
				"invalid",
				expect.objectContaining({ ok: false }),
				"pane.move",
			);
		},
	);
	it("leaves a routed close unclaimed instead of closing a persisted projection", async () => {
		const deps = dependencies({
			routeToSpaceOwner: vi.fn(async () => ({ kind: "elsewhere" as const })),
		});
		const request = {
			reqId: "close-secondary",
			action: "pane.close",
			params: { targetPanelId: "term:a", spaceId: "desktop-a" },
		};
		expect(await dispatchCliDesktopPaneRequest(request, deps)).toBe(true);
		expect(deps.routeToSpaceOwner).toHaveBeenCalledExactlyOnceWith(request);
		expect(deps.claim).not.toHaveBeenCalled();
		expect(deps.closePanel).not.toHaveBeenCalled();
		expect(deps.complete).not.toHaveBeenCalled();
	});

	it("ignores actions outside its lifecycle subset", async () => {
		const deps = dependencies();

		expect(
			await dispatchCliDesktopPaneRequest(
				{ reqId: "request-1", action: "hmux.attach", params: {} },
				deps,
			),
		).toBe(false);
		expect(deps.claim).not.toHaveBeenCalled();
	});

	it("closes the exact pane in its canonical Space and projects the legacy alias", async () => {
		const closePanel = vi.fn(async () => ({
			desktopId: "desktop-a",
			mode: "live",
		}));
		const deps = dependencies({ closePanel });

		expect(
			await dispatchCliDesktopPaneRequest(
				{
					reqId: "request-close",
					action: "pane.close",
					params: { targetPanelId: " term:a ", spaceId: " desktop-a " },
				},
				deps,
			),
		).toBe(true);
		expect(closePanel).toHaveBeenCalledWith("term:a", "desktop-a", undefined);
		expect(deps.complete).toHaveBeenCalledWith(
			"request-close",
			{
				ok: true,
				closed: {
					panelId: "term:a",
					spaceId: "desktop-a",
					desktopId: "desktop-a",
					mode: "live",
				},
			},
			"pane.close",
		);
	});

	it("closes only while the pane still publishes the binding its caller selected", async () => {
		const selected = {
			schemaVersion: 1 as const,
			runtime: "hmux_session_v1",
			source: "local" as const,
			hostId: "local",
			workspaceId: "workspace-1",
			sessionId: "session-exited",
		};
		const closePanel = vi.fn<CliDesktopPaneDependencies["closePanel"]>(async () => ({
			desktopId: "space-a",
			mode: "persisted",
		}));
		const publishedPaneBinding = vi.fn((_panelId: string, definition: unknown) =>
			definition === "rebound" ? { ...selected, sessionId: "session-new" } : selected,
		);
		const deps = dependencies({ closePanel, publishedPaneBinding });

		await dispatchCliDesktopPaneRequest(
			{
				reqId: "request-expected",
				action: "pane.close",
				params: { targetPanelId: "term:a", spaceId: "space-a", expectedBinding: selected },
			},
			deps,
		);

		const expectation = closePanel.mock.calls[0]?.[2];
		expect(closePanel).toHaveBeenCalledWith("term:a", "space-a", expect.any(Function));
		expect(expectation?.("unchanged")).toBe(true);
		expect(expectation?.("rebound")).toBe(false);
		expect(publishedPaneBinding).toHaveBeenCalledWith("term:a", "rebound");
	});

	it("refuses a malformed expected binding before closing anything", async () => {
		const deps = dependencies();

		await dispatchCliDesktopPaneRequest(
			{
				reqId: "request-bad-binding",
				action: "pane.close",
				params: { targetPanelId: "term:a", spaceId: "space-a", expectedBinding: { sessionId: "s" } },
			},
			deps,
		);

		expect(deps.closePanel).not.toHaveBeenCalled();
		expect(deps.complete).toHaveBeenCalledWith(
			"request-bad-binding",
			{ ok: false, error: { code: "invalid_request", message: "expectedBinding is invalid" } },
			"pane.close",
		);
	});

	it("rejects conflicting canonical and legacy Space identities before mutation", async () => {
		const closePanel = vi.fn(async () => null);
		const deps = dependencies({ closePanel });

		await dispatchCliDesktopPaneRequest(
			{
				reqId: "request-conflict",
				action: "pane.close",
				params: {
					targetPanelId: "term:a",
					spaceId: "space-a",
					desktopId: "space-b",
				},
			},
			deps,
		);

		expect(closePanel).not.toHaveBeenCalled();
		expect(deps.complete).toHaveBeenCalledWith(
			"request-conflict",
			{
				ok: false,
				error: {
					code: "invalid_request",
					message: "spaceId and desktopId must identify the same Space",
				},
			},
			"pane.close",
		);
	});

	it("creates a Space through the canonical action with compatible receipt keys", async () => {
		const deps = dependencies();

		expect(
			await dispatchCliDesktopPaneRequest(
				{
					reqId: "request-create-space",
					action: "space.create",
					params: { name: " Build " },
				},
				deps,
			),
		).toBe(true);
		expect(deps.complete).toHaveBeenCalledWith(
			"request-create-space",
			{
				ok: true,
				space: {
					spaceId: "desktop-new",
					desktopId: "desktop-new",
					name: "Build",
					mounted: true,
				},
				desktop: {
					spaceId: "desktop-new",
					desktopId: "desktop-new",
					name: "Build",
					mounted: true,
				},
			},
			"space.create",
		);
	});

	it("rolls back an unmounted desktop and reports the exact timeout", async () => {
		const deps = dependencies({
			waitForSpace: vi.fn(async () => undefined),
		});

		await dispatchCliDesktopPaneRequest(
			{
				reqId: "request-create",
				action: "desktop.create",
				params: { name: " Build " },
			},
			deps,
		);

		expect(deps.addSpace).toHaveBeenCalledWith("Build", true);
		expect(deps.removeSpace).toHaveBeenCalledWith("desktop-new");
		expect(deps.complete).toHaveBeenCalledWith(
			"request-create",
			{
				ok: false,
				error: {
					code: "desktop_mount_timeout",
					message: "desktop desktop-new did not publish its Dockview",
				},
			},
			"desktop.create",
		);
	});
});

it("routes a mobile open before claim and preserves exact Space authority", async () => {
	const request = {
		reqId: "open-mobile",
		action: "pane.open",
		params: { spaceId: "space", tool: "mobile" },
	};
	const forwarded = dependencies({
		routeToSpaceOwner: vi.fn(async () => ({ kind: "elsewhere" as const })),
	});
	await dispatchCliDesktopPaneRequest(request, forwarded);
	expect(forwarded.claim).not.toHaveBeenCalled();
	expect(forwarded.openMobile).not.toHaveBeenCalled();
	const owner = dependencies();
	await dispatchCliDesktopPaneRequest(request, owner);
	expect(owner.openMobile).toHaveBeenCalledExactlyOnceWith("space");
	expect(owner.complete).toHaveBeenCalledWith(
		"open-mobile",
		{
			ok: true,
			pane: {
				panelId: "mobile-pane",
				reused: true,
				spaceId: "space",
				desktopId: "space",
			},
		},
		"pane.open",
	);
});
it("refuses unscoped or unknown tool opens without creating any pane", async () => {
	for (const params of [
		{ tool: "mobile" },
		{ spaceId: "space", tool: "shell" },
	]) {
		const deps = dependencies();
		await dispatchCliDesktopPaneRequest(
			{ reqId: "invalid", action: "pane.open", params },
			deps,
		);
		expect(deps.openMobile).not.toHaveBeenCalled();
		expect(deps.complete).toHaveBeenCalledWith(
			"invalid",
			expect.objectContaining({ ok: false }),
			"pane.open",
		);
	}
});
