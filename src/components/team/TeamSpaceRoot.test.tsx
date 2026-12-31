// @vitest-environment jsdom

import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke, Channel: class {} }));

import { TeamSpaceRoot, useChannelsTabShown } from "@/components/team/TeamSpaceRoot";
import { HUB_TEAM_SPACE_ANSWER_MS } from "@/lib/ipc/teamClient";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";

afterEach(cleanup);

/** What `hub_personal` says for a backend from before the personal
 * workspace (#2651). */
const OLD_BACKEND = { code: "team_hosting_failed", because: "update" };

function Shown({ useShown = useChannelsTabShown }: { useShown?: () => boolean }) {
	return <p>{useShown() ? "channels shown" : "no channels"}</p>;
}

function ChannelsSource({ useShown, useOptionalTeamChannels }: {
	useShown: () => boolean;
	useOptionalTeamChannels: typeof import("@/components/team/TeamChannelsContext").useOptionalTeamChannels;
}) {
	return (
		<p>
			{useShown() ? "channels shown" : "no channels"}:{useOptionalTeamChannels() ? "source" : "none"}
		</p>
	);
}

function Organizations({ useShown, useOptionalTeamChannels }: {
	useShown: () => boolean;
	useOptionalTeamChannels: typeof import("@/components/team/TeamChannelsContext").useOptionalTeamChannels;
}) {
	const organizations = useOptionalTeamChannels()?.snapshot.organizations ?? [];
	return (
		<p>
			{useShown() ? "channels shown" : "no channels"}:{organizations.map((each) => each.id).join()}
		</p>
	);
}

function Workspaces({ useShown, useOptionalTeamFlows }: {
	useShown: () => boolean;
	useOptionalTeamFlows: typeof import("@/components/team/flows/TeamFlowsContext").useOptionalTeamFlows;
}) {
	const flows = useOptionalTeamFlows();
	return (
		<p>
			{useShown() ? "channels shown" : "no channels"}:{flows?.snapshot.workspaces.map((each) => each.name).join()}:
			{flows?.snapshot.hosted.map((each) => each.name).join()}
		</p>
	);
}

describe("the team space root", () => {
	it("mounts no client and makes no team call where the backend's status has no team link", async () => {
		// A release's phone hub: hosting, no team link and no personal
		// workspace; the window was left on Channels.
		mocks.invoke.mockImplementation(async (command: string) => {
			if (command === "hub_personal") throw OLD_BACKEND;
			return command === "hub_team_space" ? { link: false, hosted: 0 } : undefined;
		});
		useWindowSidebarStore.getState().setTab("spaces");
		useWindowSidebarStore.getState().setTab("channels");
		render(
			<TeamSpaceRoot>
				<Shown />
			</TeamSpaceRoot>,
		);
		await vi.waitFor(() => expect(mocks.invoke).toHaveBeenCalledWith("hub_team_space"));
		// Let the status settle, then look again.
		await new Promise((resolve) => setTimeout(resolve, 20));
		expect(screen.getByText("no channels")).toBeTruthy();
		const teamCalls = mocks.invoke.mock.calls.filter(([command]) => String(command).startsWith("plugin:team|"));
		expect(teamCalls).toEqual([]);
		expect(mocks.invoke.mock.calls.filter(([command]) => command === "hub_team_space")).toHaveLength(1);
		// The stored tab goes back to the deck, for everything that follows it.
		expect(useWindowSidebarStore.getState().tab).toBe("spaces");
	});

	it("asks the hub again soon while it can't say yet, as a backend still coming up", async () => {
		vi.resetModules();
		vi.useFakeTimers();
		try {
			const { TeamSpaceRoot: Fresh, useChannelsTabShown: shown } = await import(
				"@/components/team/TeamSpaceRoot"
			);
			let up = false;
			mocks.invoke.mockReset();
			mocks.invoke.mockImplementation(async (command: string) => {
				if (command === "hub_team_space") {
					if (!up) throw new Error("the backend is coming up");
					return { link: false, hosted: 0 };
				}
				return undefined;
			});
			render(
				<Fresh>
					<Shown useShown={shown} />
				</Fresh>,
			);
			await vi.advanceTimersByTimeAsync(0);
			const asked = () => mocks.invoke.mock.calls.filter(([command]) => command === "hub_team_space").length;
			expect(asked()).toBe(1);
			// No focus: the root asks again by itself, sooner each time it can.
			await vi.advanceTimersByTimeAsync(3_000);
			expect(asked()).toBe(2);
			up = true;
			await vi.advanceTimersByTimeAsync(6_000);
			expect(asked()).toBe(3);
			// It said: no more asking.
			await vi.advanceTimersByTimeAsync(120_000);
			expect(asked()).toBe(3);
		} finally {
			vi.useRealTimers();
		}
	});

	it("asks again when the hub's first read never answers, and shows the space once one does", async () => {
		vi.resetModules();
		vi.useFakeTimers();
		try {
			const { TeamSpaceRoot: Fresh, useChannelsTabShown: shown } = await import(
				"@/components/team/TeamSpaceRoot"
			);
			mocks.invoke.mockReset();
			let reads = 0;
			mocks.invoke.mockImplementation((command: string) => {
				if (command !== "hub_team_space") return Promise.resolve(undefined);
				reads += 1;
				// A hub status call that hangs while the backend comes up: the
				// first read never settles.
				return reads === 1 ? new Promise(() => {}) : Promise.resolve({ link: true, hosted: 1 });
			});
			render(
				<Fresh>
					<Shown useShown={shown} />
				</Fresh>,
			);
			await vi.advanceTimersByTimeAsync(0);
			expect(reads).toBe(1);
			// A focus while the read is out asks nothing more.
			window.dispatchEvent(new Event("focus"));
			await vi.advanceTimersByTimeAsync(0);
			expect(reads).toBe(1);
			// Unanswered in time, it counts as could not say, and is asked
			// again with the same backoff.
			await vi.advanceTimersByTimeAsync(HUB_TEAM_SPACE_ANSWER_MS + 2_999);
			expect(reads).toBe(1);
			await vi.advanceTimersByTimeAsync(1);
			// Asked again; and, the space there, Settings' half asks for itself.
			expect(reads).toBeGreaterThan(1);
			// The space shows on that answer, without a restart.
			await vi.waitFor(() => expect(screen.getByText("channels shown")).toBeTruthy());
		} finally {
			vi.useRealTimers();
		}
	});

	it("lists this device's workspaces while the switch is off, and asks no host", async () => {
		vi.resetModules();
		const { TeamSpaceRoot: Fresh, useChannelsTabShown: shown } = await import("@/components/team/TeamSpaceRoot");
		const { useOptionalTeamFlows } = await import("@/components/team/flows/TeamFlowsContext");
		mocks.invoke.mockReset();
		mocks.invoke.mockImplementation(async (command: string) => {
			switch (command) {
				case "hub_team_space":
					return { offered: true, link: false, hosted: 0 };
				case "plugin:team|workspaces":
					return [{ id: "org-harbor", name: "Harbor", principal: "prn-mina" }];
				case "hub_team_list":
					return [{ organization: "org-cove", name: "Cove", state: "active", founded: true }];
				default:
					return undefined;
			}
		});
		render(
			<Fresh>
				<Workspaces useShown={shown} useOptionalTeamFlows={useOptionalTeamFlows} />
			</Fresh>,
		);
		await vi.waitFor(() => expect(screen.getByText("channels shown:Harbor:Cove")).toBeTruthy());
		await new Promise((resolve) => setTimeout(resolve, 20));
		const asked = new Set(
			mocks.invoke.mock.calls.map(([command]) => String(command)).filter((command) => command.startsWith("plugin:team|")),
		);
		// What this device keeps itself, and nothing that goes to a host.
		expect([...asked].sort()).toEqual(["plugin:team|joins", "plugin:team|workspaces"]);
	});

	it("has the alerts follow the switch: they run over the link, and end with it", async () => {
		vi.resetModules();
		const stopped = vi.fn();
		const installed = vi.fn();
		vi.doMock("@/lib/team/chatAlertService", () => ({
			installChatAlerts: (store: unknown) => {
				installed(store);
				return () => stopped(store);
			},
		}));
		try {
			const { TeamSpaceRoot: Fresh } = await import("@/components/team/TeamSpaceRoot");
			const { teamSpace } = await import("@/lib/team/teamSpace");
			let link = true;
			mocks.invoke.mockReset();
			mocks.invoke.mockImplementation(async (command: string) => {
				if (command === "hub_team_space") return { offered: true, link, hosted: 0 };
				return command === "plugin:team|workspaces" || command === "hub_team_list" ? [] : undefined;
			});
			render(<Fresh>{null}</Fresh>);
			await vi.waitFor(() => expect(installed).toHaveBeenCalledTimes(1));
			const on = installed.mock.calls[0][0];
			expect(stopped).not.toHaveBeenCalled();
			// Turned off: what ran over the link has ended, and nothing is left
			// that could alert of it.
			link = false;
			teamSpace.look();
			await vi.waitFor(() => expect(stopped).toHaveBeenCalledWith(on));
			// And on again: over the new link, not the one that ended.
			link = true;
			const before = installed.mock.calls.length;
			teamSpace.look();
			await vi.waitFor(() => expect(installed.mock.calls.length).toBeGreaterThan(before));
			expect(installed.mock.lastCall?.[0]).not.toBe(on);
			expect(stopped).not.toHaveBeenCalledWith(installed.mock.lastCall?.[0]);
		} finally {
			vi.doUnmock("@/lib/team/chatAlertService");
		}
	});

	it("counts this computer's agents in Work and on the app icon even when the stored switch is off", async () => {
		vi.resetModules();
		const { installAppIconBadge } = await import("@/lib/agents/appIconBadge");
		const { readWorkUnread, waitingCount } = await import("@/lib/agents/waitingCount");
		const { useTeamUnread } = await import("@/lib/team/teamUnreadStore");
		const { conversationKey } = await import("@/lib/team/teamModel");
		const { TeamSpaceRoot: Fresh, useChannelsTabShown: shown } = await import("@/components/team/TeamSpaceRoot");
		const { useOptionalTeamChannels } = await import("@/components/team/TeamChannelsContext");
		const { useWindowSidebarStore: sidebar } = await import("@/lib/sidebar/windowSidebarStore");
		const { useStore } = await import("@/store");
		const { agentFixture } = await import("@/test/agentFixtures");
		useStore.setState({ agents: [agentFixture({ id: "ag-a" })] });
		mocks.invoke.mockReset();
		mocks.invoke.mockImplementation(
			async (command: string, args?: { operation?: string; body?: { query?: { read: string } } }) => {
				if (command === "hub_team_space") return { link: false, hosted: 0 };
				if (command !== "hub_personal") return undefined;
				switch (args?.operation) {
					case "status":
						return {
							schemaVersion: 1,
							personal: {
								on: false,
								organizationId: "org-mine",
								person: "prn-me",
								features: ["kept_notices.v1", "conversations.recent.v1"],
							},
						};
					case "query": {
						const answer = args.body?.query?.read;
						const conversation = { id: "dm", kind: "dm", parties: ["prn-me", "prn-a"], lastSeq: 3 };
						if (answer === "conversations")
							return { answer: { answer, with: { items: [{ conversation, unread: 2, lastReadSeq: 1 }] } } };
						if (answer === "recent") {
							const row = {
								conversation: "dm",
								kind: "dm",
								with: [{ kind: "agent", agentId: "ag-a", principal: "prn-a", name: "Scout" }],
								newest: { seq: 3, atMs: 5, author: "prn-a" },
							};
							return { answer: { answer, with: { items: [row] } } };
						}
						return { answer: { answer: "granted", with: [] } };
					}
					// Nothing new comes.
					case "watch":
						return new Promise(() => {});
					default:
						throw { code: "team_unreachable" };
				}
			},
		);
		const setBadge = vi.fn(async (_count: number | undefined) => {});
		const stopBadge = installAppIconBadge({ platform: "macos", setBadge });
		sidebar.getState().setTab("channels");
		try {
			render(
				<Fresh>
					<Organizations useShown={shown} useOptionalTeamChannels={useOptionalTeamChannels} />
				</Fresh>,
			);
			await vi.waitFor(() => expect(useTeamUnread.getState().agents).toBe(2));
			expect(screen.getByText("no channels:")).toBeTruthy();
			expect(sidebar.getState().tab).toBe("spaces");
			await vi.waitFor(() => expect(useTeamUnread.getState().unreadFrom).toEqual(["ag-a"]));
			expect(useTeamUnread.getState().personal?.get(conversationKey("org-mine", "dm"))).toEqual({
				unread: 2, lastSeq: 3, agentId: "ag-a",
			});
			expect(readWorkUnread()).toMatchObject({ agents: 2, unreadFrom: ["ag-a"] });
			expect(waitingCount()).toBe(2);
			await vi.waitFor(() => expect(setBadge).toHaveBeenLastCalledWith(2));
			const operations = mocks.invoke.mock.calls.filter(([cmd]) => cmd === "hub_personal").map(([, args]) => args.operation);
			expect(operations).toContain("watch");
			expect(operations).not.toContain("agents");
			expect(operations).not.toContain("switch");
			expect(mocks.invoke.mock.calls.filter(([command]) => String(command).startsWith("plugin:team|"))).toEqual([]);
		} finally {
			stopBadge();
			useStore.setState({ agents: [] });
		}
	});

	it("mounts the personal client once an uncreated workspace is founded, and stops cleanly on an older backend", async () => {
		vi.resetModules();
		vi.useFakeTimers();
		try {
			const { useTeamUnread } = await import("@/lib/team/teamUnreadStore");
			const { TeamSpaceRoot: Fresh } = await import("@/components/team/TeamSpaceRoot");
			const { PERSONAL_EMPTY_POLL_MS } = await import("@/lib/team/personalSpace");
			let founded = false;
			mocks.invoke.mockReset();
			mocks.invoke.mockImplementation(
				async (command: string, args?: { operation?: string; body?: { query?: { read: string } } }) => {
					if (command === "hub_team_space") return { link: false, hosted: 0 };
					if (command !== "hub_personal") return undefined;
					if (args?.operation === "status") {
						return {
							schemaVersion: 1,
							personal: founded
								? { on: false, organizationId: "org-new", person: "prn-me", features: ["kept_notices.v1"] }
								: { on: false, features: ["kept_notices.v1"] },
						};
					}
					if (args?.operation === "query") {
						const read = args.body?.query?.read;
						const conversation = { id: "dm", kind: "dm", parties: ["prn-me", "prn-a"], lastSeq: 1 };
						if (read === "conversations")
							return { answer: { answer: read, with: { items: [{ conversation, unread: 1, lastReadSeq: 0 }] } } };
						if (read === "recent")
							return {
								answer: {
									answer: read,
									with: {
										items: [
											{
												conversation: "dm",
												kind: "dm",
												with: [{ kind: "agent", agentId: "ag-a", principal: "prn-a", name: "Scout" }],
												newest: { seq: 1, atMs: 5, author: "prn-a" },
											},
										],
									},
								},
							};
						return { answer: { answer: "granted", with: [] } };
					}
					return new Promise(() => {});
				},
			);
			const first = render(<Fresh>{null}</Fresh>);
			await vi.advanceTimersByTimeAsync(0);
			expect(useTeamUnread.getState().agents).toBe(0);
			founded = true;
			await vi.advanceTimersByTimeAsync(PERSONAL_EMPTY_POLL_MS);
			await vi.waitFor(() => expect(useTeamUnread.getState().agents).toBe(1));
			first.unmount();

			// Older backend (no kept_notices.v1, switch off): no error and no retry loop.
			vi.resetModules();
			const { TeamSpaceRoot: Older } = await import("@/components/team/TeamSpaceRoot");
			mocks.invoke.mockReset();
			mocks.invoke.mockImplementation(async (command: string, args?: { operation?: string }) => {
				if (command === "hub_team_space") return { link: false, hosted: 0 };
				if (command === "hub_personal" && args?.operation === "status") {
					return { schemaVersion: 1, personal: { on: false, features: ["agents.v1"] } };
				}
				return undefined;
			});
			render(<Older>{null}</Older>);
			await vi.advanceTimersByTimeAsync(0);
			const statusCalls = () =>
				mocks.invoke.mock.calls.filter(([cmd, args]) => cmd === "hub_personal" && args?.operation === "status").length;
			expect(statusCalls()).toBe(1);
			await vi.advanceTimersByTimeAsync(120_000);
			expect(statusCalls()).toBe(1);
		} finally {
			vi.useRealTimers();
		}
	});

	it("shows no Channels while the personal workspace could not be opened", async () => {
		vi.resetModules();
		const { TeamSpaceRoot: Fresh, useChannelsTabShown: shown } = await import("@/components/team/TeamSpaceRoot");
		const { useOptionalTeamChannels } = await import("@/components/team/TeamChannelsContext");
		// The store the fresh root leaves the tab in.
		const { useWindowSidebarStore: sidebar } = await import("@/lib/sidebar/windowSidebarStore");
		mocks.invoke.mockReset();
		mocks.invoke.mockImplementation(async (command: string, args?: { operation?: string }) => {
			if (command === "hub_team_space") return { link: false, hosted: 0 };
			if (command !== "hub_personal") return undefined;
			// On, and its store could not open it: no workspace named.
			if (args?.operation === "status") return { schemaVersion: 1, personal: { on: true } };
			throw { code: "team_unreachable" };
		});
		sidebar.getState().setTab("channels");
		render(
			<Fresh>
				<ChannelsSource useShown={shown} useOptionalTeamChannels={useOptionalTeamChannels} />
			</Fresh>,
		);
		await vi.waitFor(() =>
			expect(mocks.invoke.mock.calls.some(([command]) => command === "hub_personal")).toBe(true),
		);
		await new Promise((resolve) => setTimeout(resolve, 20));
		// The tab would open a view with nothing under it.
		expect(screen.getByText("no channels:none")).toBeTruthy();
		expect(sidebar.getState().tab).toBe("spaces");
	});
});
