import { describe, expect, it, vi } from "vitest";
import {
	type CliSpaceOwnerRoutingDependencies,
	resolveSpaceOwner,
	routeCliRequestToSpaceOwner,
	type SpaceOwnerCollector,
	type SpaceOwnerObservation,
} from "@/lib/cli/cliSpaceOwnerRouting";

function observation(
	spaceId: string,
	windowLabel: string,
	options: { mounted: boolean; active: boolean },
): SpaceOwnerObservation {
	return { spaceId, windowLabel, ...options };
}

/** Every listed window answers that it has not mounted the Space. */
function unmountedCollector(
	currentWindowLabel: string,
	windowLabels: string[],
	space: { id: string; kind?: "popout" } | undefined,
): SpaceOwnerCollector {
	let respond: (payload: unknown) => void = () => undefined;
	return {
		currentWindowLabel: () => currentWindowLabel,
		listWindowLabels: async () => windowLabels,
		readLocal: (spaceId) =>
			observation(spaceId, currentWindowLabel, {
				mounted: false,
				active: false,
			}),
		readSpace: () => space,
		listenResponse: async (listener) => {
			respond = listener;
			return () => undefined;
		},
		emitRequest: async (windowLabel, request) => {
			respond({
				requestId: request.requestId,
				sample: observation(request.spaceId, windowLabel, {
					mounted: false,
					active: false,
				}),
			});
		},
	};
}

/** For a Space that an open window shows or may show. */
const noOwnWindow = {
	ownWindowLabel: () => undefined,
	openOwnWindow: async () => undefined,
	shownHere: async () => {},
};

describe("presentation Space owner routing", () => {
	it("routes a move to its source owner without replacing its destination", async () => {
		const resolveOwner = vi.fn(async () => "win-100-2");
		const forward = vi.fn(async () => undefined);
		const request = {
			reqId: "move",
			action: "pane.move",
			params: {
				targetPanelId: "pane",
				fromSpaceId: "source",
				spaceId: "target",
			},
		};
		await routeCliRequestToSpaceOwner(request, {
			currentWindowLabel: () => "main",
			activeSpaceId: () => "unrelated",
			...noOwnWindow,
			resolveOwner,
			forward,
		});
		expect(resolveOwner).toHaveBeenCalledWith("source");
		expect(forward).toHaveBeenCalledWith("win-100-2", {
			...request,
			params: { ...request.params, windowLabel: "win-100-2" },
		});
	});
	it("routes an omitted Space to the active Space's mounted owner", async () => {
		const forward = vi.fn(async () => undefined);
		const dependencies = {
			currentWindowLabel: () => "main",
			activeSpaceId: () => "space-active",
			...noOwnWindow,
			resolveOwner: vi.fn(async () => "win-100-2"),
			forward,
		};
		await expect(
			routeCliRequestToSpaceOwner(
				{
					reqId: "default-space",
					action: "hmux.create",
					params: { cwd: "/plain" },
				},
				dependencies,
			),
		).resolves.toEqual({ kind: "elsewhere" });
		expect(dependencies.resolveOwner).toHaveBeenCalledWith("space-active");
		expect(forward).toHaveBeenCalledExactlyOnceWith("win-100-2", {
			reqId: "default-space",
			action: "hmux.create",
			params: {
				cwd: "/plain",
				spaceId: "space-active",
				windowLabel: "win-100-2",
			},
		});
	});
	it("selects the active mounted owner across live workspace windows", async () => {
		let respond: (payload: unknown) => void = () => undefined;
		const stop = vi.fn();
		const dependencies: SpaceOwnerCollector = {
			currentWindowLabel: () => "main",
			listWindowLabels: async () => [
				"main",
				"win-100-1",
				"win-100-2",
				"win-diff-agent",
			],
			readLocal: (spaceId) =>
				observation(spaceId, "main", {
					mounted: true,
					active: false,
				}),
			readSpace: (id) => ({ id }),
			listenResponse: async (listener) => {
				respond = listener;
				return stop;
			},
			emitRequest: async (windowLabel, request) => {
				respond({
					requestId: request.requestId,
					sample: observation(request.spaceId, windowLabel, {
						mounted: true,
						active: windowLabel === "win-100-2",
					}),
				});
			},
		};

		await expect(
			resolveSpaceOwner("space-target", dependencies, 20),
		).resolves.toBe("win-100-2");
		expect(stop).toHaveBeenCalledOnce();
	});

	it("keeps a warm local mount when no active owner exists", async () => {
		const dependencies: SpaceOwnerCollector = {
			currentWindowLabel: () => "main",
			listWindowLabels: async () => ["main"],
			readLocal: (spaceId) =>
				observation(spaceId, "main", {
					mounted: true,
					active: false,
				}),
			readSpace: (id) => ({ id }),
			listenResponse: async () => () => undefined,
			emitRequest: async () => undefined,
		};

		await expect(
			resolveSpaceOwner("space-target", dependencies, 20),
		).resolves.toBe("main");
	});

	it("gives a Space no window shows to the window that mounts it", async () => {
		// The Agent's large window cannot mount a Space, so the Space's own
		// window presents it even while the large window has the request.
		await expect(
			resolveSpaceOwner(
				"space-target",
				unmountedCollector("win-session-agent", ["main", "win-100-1"], {
					id: "space-target",
				}),
				20,
			),
		).resolves.toBe("main");
		await expect(
			resolveSpaceOwner(
				"space-target",
				unmountedCollector("win-100-1", ["main", "win-100-1"], {
					id: "space-target",
				}),
				20,
			),
		).resolves.toBe("main");
	});

	it("gives an unshown Space to another window that can mount it", async () => {
		await expect(
			resolveSpaceOwner(
				"space-target",
				unmountedCollector("win-presentation", ["win-100-2", "win-100-1"], {
					id: "space-target",
				}),
				20,
			),
		).resolves.toBe("win-100-1");
		await expect(
			resolveSpaceOwner(
				"space-popout",
				unmountedCollector(
					"main",
					["main", "win-100-1", "win-popout-space-popout"],
					{ id: "space-popout", kind: "popout" },
				),
				20,
			),
		).resolves.toBe("win-popout-space-popout");
	});

	it("leaves an unknown or unshowable Space to the receiving window", async () => {
		await expect(
			resolveSpaceOwner(
				"space-gone",
				unmountedCollector("win-session-agent", ["main"], undefined),
				20,
			),
		).resolves.toBeUndefined();
		await expect(
			resolveSpaceOwner(
				"space-popout",
				unmountedCollector("win-session-agent", ["main"], {
					id: "space-popout",
					kind: "popout",
				}),
				20,
			),
		).resolves.toBeUndefined();
	});

	it("uses an active local owner without a window census", async () => {
		const listWindowLabels = vi.fn(async () => ["main", "win-100-1"]);
		const dependencies: SpaceOwnerCollector = {
			currentWindowLabel: () => "main",
			listWindowLabels,
			readLocal: (spaceId) =>
				observation(spaceId, "main", {
					mounted: true,
					active: true,
				}),
			readSpace: (id) => ({ id }),
			listenResponse: async () => () => undefined,
			emitRequest: async () => undefined,
		};

		await expect(
			resolveSpaceOwner("space-target", dependencies, 20),
		).resolves.toBe("main");
		expect(listWindowLabels).not.toHaveBeenCalled();
	});

	it.each(["hmux.create", "pane.close"])(
		"forwards %s once and lets the target become its writer",
		async (action) => {
			const forward = vi.fn(async () => undefined);
			const dependencies: CliSpaceOwnerRoutingDependencies = {
				currentWindowLabel: () => "main",
				activeSpaceId: () => "space-active",
				...noOwnWindow,
				resolveOwner: async () => "win-100-2",
				forward,
			};
			const params = { spaceId: "space-target", targetPanelId: "term:a" };

			await expect(
				routeCliRequestToSpaceOwner(
					{ reqId: "request-1", action, params },
					dependencies,
				),
			).resolves.toEqual({ kind: "elsewhere" });
			expect(forward).toHaveBeenCalledOnce();
			expect(forward).toHaveBeenCalledWith("win-100-2", {
				reqId: "request-1",
				action,
				params: { ...params, windowLabel: "win-100-2" },
			});
		},
	);

	it("trusts an explicitly routed target without another owner query", async () => {
		const resolveOwner = vi.fn(async () => "main");
		const dependencies: CliSpaceOwnerRoutingDependencies = {
			currentWindowLabel: () => "win-100-2",
			activeSpaceId: () => "space-active",
			...noOwnWindow,
			resolveOwner,
			forward: vi.fn(async () => undefined),
		};

		await expect(
			routeCliRequestToSpaceOwner(
				{
					reqId: "request-2",
					action: "pane.close",
					params: {
						spaceId: "space-target",
						windowLabel: "win-100-2",
					},
				},
				dependencies,
			),
		).resolves.toEqual({ kind: "local", spaceId: "space-target" });
		expect(resolveOwner).not.toHaveBeenCalled();
	});

	it.each([
		["pane.open", { spaceId: "space-target", tool: "file", path: "/a.png" }],
		["pane.close", { targetPanelId: "term:a" }],
	])(
		"leaves %s addressed to another window to that window",
		async (action, params) => {
			// Every window receives every request; only the addressed one runs it.
			const dependencies: CliSpaceOwnerRoutingDependencies = {
				currentWindowLabel: () => "win-session-agent",
				activeSpaceId: () => "space-active",
				...noOwnWindow,
				resolveOwner: vi.fn(async () => "main"),
				forward: vi.fn(async () => undefined),
			};

			await expect(
				routeCliRequestToSpaceOwner(
					{
						reqId: "request-3",
						action,
						params: { ...params, windowLabel: "main" },
					},
					dependencies,
				),
			).resolves.toEqual({ kind: "elsewhere" });
			expect(dependencies.resolveOwner).not.toHaveBeenCalled();
			expect(dependencies.forward).not.toHaveBeenCalled();
		},
	);

	it("does not narrow a legacy unscoped close to the active Space", async () => {
		const dependencies = {
			currentWindowLabel: () => "main",
			activeSpaceId: () => "space-active",
			...noOwnWindow,
			resolveOwner: vi.fn(async () => "win-100-2"),
			forward: vi.fn(),
		};
		await expect(
			routeCliRequestToSpaceOwner(
				{
					reqId: "unscoped",
					action: "pane.close",
					params: { targetPanelId: "term:a" },
				},
				dependencies,
			),
		).resolves.toEqual({ kind: "local" });
		expect(dependencies.resolveOwner).not.toHaveBeenCalled();
	});

	describe("a Space whose own window is not open", () => {
		const home = "win-popout-space-popout";
		const request = (action = "hmux.create") => ({
			reqId: "closed-window",
			action,
			params: { spaceId: "space-popout", cwd: "/repo" },
		});
		const dependencies = (
			over: Partial<CliSpaceOwnerRoutingDependencies> = {},
		) => ({
			currentWindowLabel: () => "main",
			activeSpaceId: () => "space-active",
			resolveOwner: vi.fn(async (): Promise<string | undefined> => undefined),
			forward: vi.fn(async () => undefined),
			ownWindowLabel: vi.fn((): string | undefined => home),
			openOwnWindow: vi.fn(async (): Promise<string | undefined> => home),
			shownHere: vi.fn(async () => {}),
			...over,
		});

		it.each(["hmux.create", "pane.open", "space.activate", "desktop.activate"])(
			"is opened by the main window for %s, and the request runs there",
			async (action) => {
				const source = dependencies();
				await expect(
					routeCliRequestToSpaceOwner(request(action), source),
				).resolves.toEqual({ kind: "elsewhere" });
				expect(source.ownWindowLabel).toHaveBeenCalledWith("space-popout");
				expect(source.openOwnWindow).toHaveBeenCalledExactlyOnceWith(
					"space-popout",
				);
				expect(source.forward).toHaveBeenCalledExactlyOnceWith(home, {
					...request(action),
					params: { ...request(action).params, windowLabel: home },
				});
				expect(source.shownHere).not.toHaveBeenCalled();
			},
		);

		it("says that the window is still opening when it does not show the Space in time", async () => {
			const source = dependencies({
				openOwnWindow: vi.fn(async () => undefined),
			});
			await expect(
				routeCliRequestToSpaceOwner(request(), source),
			).rejects.toMatchObject({
				name: "PaneCommandError",
				code: "pane_not_found",
				message:
					"Space space-popout is still opening in its own window; run the command again",
			});
			expect(source.openOwnWindow).toHaveBeenCalledOnce();
			expect(source.forward).not.toHaveBeenCalled();
		});

		it("is left to the main window by every other window", async () => {
			for (const label of [
				"win-100-1",
				"win-session-agent",
				"win-popout-other",
			]) {
				const source = dependencies({ currentWindowLabel: () => label });
				await expect(
					routeCliRequestToSpaceOwner(request(), source),
				).resolves.toEqual({ kind: "elsewhere" });
				expect(source.openOwnWindow).not.toHaveBeenCalled();
				expect(source.forward).not.toHaveBeenCalled();
			}
		});

		it("opens no window when the Space's own window shows it", async () => {
			for (const label of ["main", "win-100-1"]) {
				const source = dependencies({
					currentWindowLabel: () => label,
					resolveOwner: vi.fn(async () => home),
				});
				await expect(
					routeCliRequestToSpaceOwner(request(), source),
				).resolves.toEqual({ kind: "elsewhere" });
				expect(source.openOwnWindow).not.toHaveBeenCalled();
				expect(source.forward).toHaveBeenCalledExactlyOnceWith(
					home,
					expect.objectContaining({ reqId: "closed-window" }),
				);
			}
		});

		// A pane lookup can leave the Space mounted in a window that does not
		// show it. What runs on such a copy is seen by nobody.
		it.each(["main", "win-100-2"])(
			"is opened also when %s holds a copy of the Space",
			async (holder) => {
				const source = dependencies({
					resolveOwner: vi.fn(async () => holder),
				});
				await expect(
					routeCliRequestToSpaceOwner(request(), source),
				).resolves.toEqual({ kind: "elsewhere" });
				expect(source.openOwnWindow).toHaveBeenCalledExactlyOnceWith(
					"space-popout",
				);
				expect(source.forward).toHaveBeenCalledExactlyOnceWith(
					home,
					expect.objectContaining({ reqId: "closed-window" }),
				);
			},
		);

		it("is left to the main window by a window that holds a copy of the Space", async () => {
			const source = dependencies({
				currentWindowLabel: () => "win-100-2",
				resolveOwner: vi.fn(async () => "win-100-2"),
			});
			await expect(
				routeCliRequestToSpaceOwner(request(), source),
			).resolves.toEqual({ kind: "elsewhere" });
			expect(source.openOwnWindow).not.toHaveBeenCalled();
			expect(source.forward).not.toHaveBeenCalled();
		});

		it("leaves closing a pane to a window that holds the Space, as before", async () => {
			const close = {
				reqId: "saved",
				action: "pane.close",
				params: { targetPanelId: "pane", spaceId: "space-popout" },
			};
			const holder = dependencies({ resolveOwner: vi.fn(async () => "main") });
			await expect(routeCliRequestToSpaceOwner(close, holder)).resolves.toEqual(
				{ kind: "local", spaceId: "space-popout" },
			);
			const other = dependencies({
				currentWindowLabel: () => "win-100-1",
				resolveOwner: vi.fn(async () => "main"),
			});
			await expect(routeCliRequestToSpaceOwner(close, other)).resolves.toEqual({
				kind: "elsewhere",
			});
			expect(other.forward).toHaveBeenCalledExactlyOnceWith(
				"main",
				expect.objectContaining({ reqId: "saved" }),
			);
			for (const source of [holder, other])
				expect(source.openOwnWindow).not.toHaveBeenCalled();
		});

		it.each([
			["pane.close", { targetPanelId: "pane", spaceId: "space-popout" }],
			[
				"pane.move",
				{
					targetPanelId: "pane",
					fromSpaceId: "space-popout",
					spaceId: "target",
				},
			],
		])(
			"opens no window for %s, which the saved layout serves",
			async (action, params) => {
				// As before, the window that has the request answers it.
				for (const label of ["main", "win-100-1"]) {
					const source = dependencies({ currentWindowLabel: () => label });
					await expect(
						routeCliRequestToSpaceOwner(
							{ reqId: "saved", action, params },
							source,
						),
					).resolves.toEqual({ kind: "local", spaceId: "space-popout" });
					expect(source.openOwnWindow).not.toHaveBeenCalled();
					expect(source.forward).not.toHaveBeenCalled();
				}
			},
		);

		it("opens no window for a Space other windows show, or one that is gone", async () => {
			for (const label of ["main", "win-100-1", "win-popout-other"]) {
				const source = dependencies({
					currentWindowLabel: () => label,
					ownWindowLabel: vi.fn(() => undefined),
				});
				await expect(
					routeCliRequestToSpaceOwner(request(), source),
				).resolves.toEqual({ kind: "local", spaceId: "space-popout" });
				expect(source.openOwnWindow).not.toHaveBeenCalled();
				expect(source.forward).not.toHaveBeenCalled();
			}
		});
	});

	describe("a Space's own window that still loads its page", () => {
		const home = "win-popout-space-popout";
		const loading = () => {
			let show = () => {};
			const source = {
				currentWindowLabel: () => home,
				activeSpaceId: () => "space-active",
				resolveOwner: vi.fn(async (): Promise<string | undefined> => home),
				forward: vi.fn(async () => undefined),
				ownWindowLabel: (spaceId: string) =>
					spaceId === "space-popout" ? home : undefined,
				openOwnWindow: vi.fn(async () => undefined),
				shownHere: vi.fn(
					() =>
						new Promise<void>((resolve) => {
							show = resolve;
						}),
				),
			};
			return { source, show: () => show() };
		};

		it.each([
			["handed to it", { spaceId: "space-popout", windowLabel: home }, 0],
			["it heard itself", { spaceId: "space-popout" }, 1],
		])(
			"answers a request %s once it shows the Space",
			async (_how, params, censuses) => {
				const { source, show } = loading();
				let answer: unknown = "none yet";
				const routed = routeCliRequestToSpaceOwner(
					{ reqId: "early", action: "hmux.create", params },
					source,
				).then((route) => {
					answer = route;
				});
				await vi.waitFor(() =>
					expect(source.shownHere).toHaveBeenCalledExactlyOnceWith(
						"space-popout",
					),
				);
				// Its handler would find no panes to work on yet.
				expect(answer).toBe("none yet");

				show();
				await routed;
				expect(answer).toEqual({ kind: "local", spaceId: "space-popout" });
				expect(source.resolveOwner).toHaveBeenCalledTimes(censuses);
				expect(source.forward).not.toHaveBeenCalled();
			},
		);

		it("does not wait for a request that is another window's, or names no Space", async () => {
			const { source } = loading();
			await expect(
				routeCliRequestToSpaceOwner(
					{
						reqId: "other",
						action: "hmux.create",
						params: { spaceId: "space-popout", windowLabel: "main" },
					},
					source,
				),
			).resolves.toEqual({ kind: "elsewhere" });
			await expect(
				routeCliRequestToSpaceOwner(
					{
						reqId: "unscoped",
						action: "pane.close",
						params: { targetPanelId: "term:a" },
					},
					source,
				),
			).resolves.toEqual({ kind: "local" });
			await expect(
				routeCliRequestToSpaceOwner(
					{
						reqId: "shown-elsewhere",
						action: "hmux.create",
						params: { spaceId: "space-b" },
					},
					{ ...source, resolveOwner: vi.fn(async () => "win-100-2") },
				),
			).resolves.toEqual({ kind: "elsewhere" });
			expect(source.shownHere).not.toHaveBeenCalled();
		});

		it("is not waited for in a window that is not the Space's own", async () => {
			// The main window closes a pane of the Space from its saved layout.
			const { source } = loading();
			await expect(
				routeCliRequestToSpaceOwner(
					{
						reqId: "saved",
						action: "pane.close",
						params: { targetPanelId: "pane", spaceId: "space-popout" },
					},
					{
						...source,
						currentWindowLabel: () => "main",
						resolveOwner: vi.fn(async () => undefined),
					},
				),
			).resolves.toEqual({ kind: "local", spaceId: "space-popout" });
			expect(source.shownHere).not.toHaveBeenCalled();
		});
	});
});
