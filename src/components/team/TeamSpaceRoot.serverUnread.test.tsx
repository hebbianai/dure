// @vitest-environment jsdom
// End-to-end integration test for #2997: server agents' unread messages count
// on both the Work rail icon and the app icon badge even while Work is not
// the active screen, sum with local unread without double counting, clear
// immediately when read on any screen or window, and run no polling timer
// while a server stays connected.

import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { agentFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

const tauri = vi.hoisted(() => ({
	invoke: vi.fn(),
	listeners: new Map<string, Set<(event: { payload: unknown }) => void>>(),
}));

vi.mock("@tauri-apps/api/core", () => ({
	invoke: tauri.invoke,
	Channel: class {},
}));
vi.mock("@tauri-apps/api/event", () => ({
	listen: vi.fn(async (event: string, handler: (e: { payload: unknown }) => void) => {
		let set = tauri.listeners.get(event);
		if (!set) {
			set = new Set();
			tauri.listeners.set(event, set);
		}
		set.add(handler);
		return () => {
			set?.delete(handler);
		};
	}),
	emit: vi.fn(async () => undefined),
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getCurrentWebviewWindow: () => ({ label: "main" }),
}));
vi.mock("@/lib/ipc/dureSchedule", () => ({
	createScheduleClient: () => ({ list: vi.fn(async () => []) }),
}));
vi.mock("@/lib/plugins/usePluginPermissionWorkspace", () => ({
	usePluginsEnabled: () => new Set<string>(),
}));
vi.mock("@/lib/workspace/window/windows", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/workspace/window/windows")>()),
	isMainWindow: () => true,
}));

const FEATURES = ["kept_notices.v1", "conversations.recent.v1"];

function serverAgent(id: string, profile: string): Agent {
	return agentFixture({
		id,
		name: id,
		runtimeBinding: {
			runtime: "hmux_managed_v1",
			source: "ssh",
			backendProfileId: profile,
		},
	} as Partial<Agent>);
}

function emitTauriEvent(event: string, payload: unknown) {
	for (const handler of tauri.listeners.get(event) ?? []) {
		handler({ payload });
	}
}

beforeEach(() => {
	vi.resetModules();
	vi.useFakeTimers({ now: 1_797_760_000_000 });
	tauri.invoke.mockReset();
	tauri.listeners.clear();
});

afterEach(() => {
	cleanup();
	vi.useRealTimers();
	vi.restoreAllMocks();
});

describe("server agent unread counts on Work rail and app icon badge (#2997)", () => {
	it(
		"counts server and local unread without double counting while Spaces is active, runs no polling timer while connected, and clears immediately when read on any screen",
		async () => {
		const { TeamSpaceRoot } = await import("@/components/team/TeamSpaceRoot");
		const { ActivityRail } = await import("@/components/sidebar/ActivityRail");
		const { installAppIconBadge } = await import("@/lib/agents/appIconBadge");
		const { t } = await import("@/lib/i18n");
		const { useWindowSidebarStore } = await import("@/lib/sidebar/windowSidebarStore");
		const {
			directConversations,
			watchDirectConversations,
		} = await import("@/lib/team/direct/appDirectConversations");
		const { useTeamUnread } = await import("@/lib/team/teamUnreadStore");
		const { useStore } = await import("@/store");

		// Active tab is Spaces, NOT Work.
		useWindowSidebarStore.setState({ open: true, tab: "spaces" });
		useStore.setState({
			agents: [agentFixture({ id: "loc-agent" }), serverAgent("srv-agent", "build")],
		});

		let serverUnread = 2;
		let serverSeq = 2;
		let serverCursor = 0;
		let serverStatusCalls = 0;
		let serverQueryCalls = 0;
		let serverWatchCalls = 0;
		const serverWatches: ((page: unknown) => void)[] = [];

		let localUnread = 1;
		const localWatches: ((page: unknown) => void)[] = [];

		const wakeServer = async () => {
			if (serverWatches.length === 0) await vi.advanceTimersByTimeAsync(1_000);
			const waiting = serverWatches.splice(0);
			for (const resolve of waiting) {
				resolve({
					answer: {
						answer: "watched",
						with: {
							gap: false,
							events: [{ seq: serverSeq, event: { event: "members" } }],
							cursor: `srv-k${++serverCursor}`,
						},
					},
				});
			}
			await vi.advanceTimersByTimeAsync(0);
		};

		tauri.invoke.mockImplementation(
			async (
				command: string,
				args?: {
					backend?: { profile?: string };
					operation?: string;
					body?: { cursor?: string; query?: { read?: string } };
				},
			) => {
				if (command === "hub_team_space") return { link: false, hosted: 0 };
				if (command === "dure_backend_profiles") {
					return {
						schemaVersion: 1,
						profiles: [
							{
								id: "local",
								default: true,
								kind: "local",
								target: { source: "local", hostId: "local" },
								missingCapabilities: [],
								protocolSupported: true,
							},
							{
								id: "build",
								default: false,
								kind: "ssh",
								target: {
									source: "ssh",
									hostId: "build",
									remote: { host: "build.example", port: 22, user: "dev" },
								},
								missingCapabilities: [],
								protocolSupported: true,
							},
						],
					};
				}
				if (command !== "hub_personal") return undefined;

				const profile = args?.backend?.profile;
				if (profile === "local") {
					switch (args?.operation) {
						case "status":
							return {
								schemaVersion: 1,
								personal: {
									on: true,
									organizationId: "org-local",
									person: "prn-me-local",
									features: FEATURES,
								},
							};
						case "agents":
							return {
								schemaVersion: 1,
								agents: [{ agentId: "loc-agent", principal: "prn-loc-agent" }],
							};
						case "query":
							if (args.body?.query?.read === "recent") {
								return {
									answer: {
										answer: "recent",
										with: {
											items: [
												{
													conversation: "dm-loc",
													kind: "dm",
													with: [
														{
															principal: "prn-loc-agent",
															kind: "agent",
															agentId: "loc-agent",
															name: "Local",
														},
													],
													newest: {
														seq: 1,
														atMs: 1_000,
														author: "prn-loc-agent",
														text: "local hello",
														files: 0,
													},
													unread: localUnread,
													lastReadSeq: localUnread > 0 ? 0 : 1,
												},
											],
										},
									},
								};
							}
							return {
								answer: {
									answer: "conversations",
									with: {
										items: [
											{
												conversation: {
													id: "dm-loc",
													kind: "dm",
													visibility: "private",
													parties: ["prn-me-local", "prn-loc-agent"],
													lastSeq: 1,
												},
												lastReadSeq: localUnread > 0 ? 0 : 1,
												unread: localUnread,
												mentions: 0,
											},
										],
									},
								},
							};
						case "watch":
							if (args.body?.cursor === undefined) {
								return {
									answer: {
										answer: "watched",
										with: { gap: true, events: [], cursor: "loc-k1" },
									},
								};
							}
							return new Promise((resolve) => localWatches.push(resolve));
						default:
							return undefined;
					}
				}

				if (profile === "build") {
					switch (args?.operation) {
						case "status":
							serverStatusCalls += 1;
							return {
								schemaVersion: 1,
								personal: {
									on: true,
									organizationId: "org-build",
									person: "prn-me-build",
									features: FEATURES,
								},
							};
						case "query":
							serverQueryCalls += 1;
							return {
								answer: {
									answer: "recent",
									with: {
										items: [
											{
												conversation: "dm-srv",
												kind: "dm",
												with: [
													{
														principal: "prn-srv-agent",
														kind: "agent",
														agentId: "srv-agent",
														name: "Build Agent",
													},
												],
												newest: {
													seq: serverSeq,
													atMs: 2_000,
													author: "prn-srv-agent",
													text: "build done",
													files: 0,
												},
												unread: serverUnread,
												lastReadSeq: serverUnread > 0 ? serverSeq - serverUnread : serverSeq,
											},
										],
									},
								},
							};
						case "watch":
							serverWatchCalls += 1;
							if (args.body?.cursor === undefined) {
								return {
									answer: {
										answer: "watched",
										with: { gap: true, events: [], cursor: `srv-k${++serverCursor}` },
									},
								};
							}
							return new Promise((resolve) => serverWatches.push(resolve));
						default:
							return undefined;
					}
				}

				return undefined;
			},
		);

		const setBadge = vi.fn(async (_count: number | undefined) => undefined);
		const stopBadge = installAppIconBadge({ setBadge, platform: "macos" });

		render(
			<TeamSpaceRoot>
				<ActivityRail onOpenSettings={vi.fn()} />
			</TeamSpaceRoot>,
		);

		await act(async () => {
			await vi.advanceTimersByTimeAsync(0);
		});

		// Work is NOT active (Spaces is active), yet Work rail badge AND app icon badge both count 1 local + 2 server = 3.
		expect(useWindowSidebarStore.getState().tab).toBe("spaces");
		expect(
			screen.getByRole("button", {
				name: `${t("work.title")} · ${t("team.rail.unread", { count: 3 })}`,
			}).textContent,
		).toBe("3");
		expect(setBadge.mock.lastCall).toEqual([3]);

		// Opening Work's full list watch does NOT double-count local unread or open a second watch on the server.
		const stopWorkList = watchDirectConversations();
		await act(async () => {
			await vi.advanceTimersByTimeAsync(0);
		});
		expect(useTeamUnread.getState()).toMatchObject({
			channels: 0,
			agents: 1,
			serverAgents: 2,
		});
		expect(
			screen.getByRole("button", {
				name: `${t("work.title")} · ${t("team.rail.unread", { count: 3 })}`,
			}).textContent,
		).toBe("3");
		expect(setBadge.mock.lastCall).toEqual([3]);
		expect(serverStatusCalls).toBe(1);
		expect(serverWatchCalls).toBe(2); // initial gap + 1 held long-poll watch
		stopWorkList();

		// No polling timer runs while the server stays connected and quiet.
		const steady = {
			status: serverStatusCalls,
			query: serverQueryCalls,
			watch: serverWatchCalls,
		};
		await act(async () => {
			await vi.advanceTimersByTimeAsync(60 * 60_000);
		});
		expect({
			status: serverStatusCalls,
			query: serverQueryCalls,
			watch: serverWatchCalls,
		}).toEqual(steady);

		// Another message arrives from the server agent: both badges immediately increment to 4.
		serverSeq = 3;
		serverUnread = 3;
		await act(async () => {
			await wakeServer();
		});
		expect(
			screen.getByRole("button", {
				name: `${t("work.title")} · ${t("team.rail.unread", { count: 4 })}`,
			}).textContent,
		).toBe("4");
		expect(setBadge.mock.lastCall).toEqual([4]);

		// Reading the server conversation in this window immediately drops server unread to 0 (leaving local's 1).
		act(() => {
			directConversations().heardReadMark("build", "dm-srv", 3);
		});
		expect(
			screen.getByRole("button", {
				name: `${t("work.title")} · ${t("team.rail.unread", { count: 1 })}`,
			}).textContent,
		).toBe("1");
		expect(setBadge.mock.lastCall).toEqual([1]);

		// A newer server message arrives, then is read in another window via the shared read-mark broadcast.
		serverSeq = 4;
		serverUnread = 1;
		await act(async () => {
			await wakeServer();
		});
		expect(setBadge.mock.lastCall).toEqual([2]);

		act(() => {
			emitTauriEvent("team:read-mark", {
				window: "popout-1",
				value: { organization: "org-build", conversation: "dm-srv", seq: 4 },
			});
		});
		expect(
			screen.getByRole("button", {
				name: `${t("work.title")} · ${t("team.rail.unread", { count: 1 })}`,
			}).textContent,
		).toBe("1");
		expect(setBadge.mock.lastCall).toEqual([1]);

		// Clearing local unread too brings both badges all the way down to 0 / undefined.
		localUnread = 0;
		act(() => {
			useTeamUnread.setState({ agents: 0, unreadFrom: [] });
		});
		expect(screen.getByRole("button", { name: t("work.title") }).textContent).toBe("");
		expect(setBadge.mock.lastCall).toEqual([undefined]);

		stopBadge();
		},
		15_000,
	);
});
