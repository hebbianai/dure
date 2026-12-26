// @vitest-environment jsdom
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ActivityRail } from "@/components/sidebar/ActivityRail";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { installAppIconBadge } from "@/lib/agents/appIconBadge";
import { readWorkUnread } from "@/lib/agents/waitingCount";
import { t } from "@/lib/i18n";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import {
	directConversations,
	watchDirectConversations,
} from "@/lib/team/direct/appDirectConversations";
import {
	rememberServer,
	useDirectMemory,
} from "@/lib/team/direct/directMemory";
import { conversationKey } from "@/lib/team/teamModel";
import { useTeamUnread } from "@/lib/team/teamUnreadStore";
import {
	followWorkListedRows,
	readWorkListedRows,
} from "@/lib/work/workListedRows";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { readWorkConversationList } from "@/lib/work/workRows";
import { changeRow } from "@/lib/work/workSections";
import { useStore } from "@/store";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";

const native = vi.hoisted(() => ({
	invoke: vi.fn(),
	events: new Map<string, (event: { payload: unknown }) => void>(),
}));
vi.mock("@tauri-apps/api/core", () => ({
	invoke: native.invoke,
	Channel: class {},
}));
vi.mock("@tauri-apps/api/event", () => ({
	listen: async (
		name: string,
		receive: (event: { payload: unknown }) => void,
	) => {
		native.events.set(name, receive);
		return () => native.events.delete(name);
	},
	emit: vi.fn(),
}));

const stops: (() => void)[] = [];
const initial = useStore.getState();
afterEach(() => {
	cleanup();
	for (const stop of stops.splice(0)) stop();
	directConversations().setSources([]);
	useDirectMemory.setState({ servers: {}, kept: {} });
	useWorkListChoices.setState(useWorkListChoices.getInitialState(), true);
	useStore.setState({ agents: initial.agents, sshHosts: initial.sshHosts });
	useAgentAttention.setState(useAgentAttention.getInitialState(), true);
	useTeamUnread.setState(useTeamUnread.getInitialState(), true);
	vi.useRealTimers();
});

const server = agentFixture({
	id: "lead",
	notificationsMuted: true,
	runtimeBinding: {
		...managedBindingFixture(),
		source: "ssh",
		hostId: "build",
		backendProfileId: "build",
		createIdempotencyKey: "create",
		commandBridgeNonce: "nonce",
	},
});

async function spaces(unread: number, menu = true, muted = true) {
	vi.useFakeTimers();
	useWindowSidebarStore.setState({ tab: "spaces", open: true });
	useStore.setState({ agents: [{ ...server, notificationsMuted: muted || undefined }] });
	rememberServer("build");
	rememberServer("alias");
	const local = {
		id: "local",
		default: true,
		kind: "local",
		target: { source: "local", hostId: "local" },
	};
	const remote = { host: "build.example", port: 22, user: "me" };
	const profiles = [
		local,
		...["build", "alias"].map((id) => ({
			id,
			default: false,
			kind: "ssh",
			target: { source: "ssh", hostId: id, remote },
		})),
	];
	let seq = 1 + unread;
	// A read on a phone wakes the personal watch with a gap, without a new message.
	const watches: {
		resolve(answer: unknown): void;
		reject(error: unknown): void;
	}[] = [];
	const gap = {
		answer: {
			answer: "watched",
			with: { gap: true, events: [], cursor: "next" },
		},
	};
	native.invoke.mockImplementation(async (command, args) => {
		if (command === "dure_backend_profiles")
			return {
				schemaVersion: 1,
				profiles: profiles.map((profile) => ({
					...profile,
					missingCapabilities: [],
					protocolSupported: true,
				})),
			};
		if (command !== "hub_personal") return;
		const here = args.backend.profile === "local";
		if (args.operation === "status")
			return {
				personal: {
					organizationId: here ? "here" : "there",
					person: "me",
					features: ["kept_notices.v1", "conversations.recent.v1"],
				},
			};
		if (args.operation === "watch") {
			if (!args.body.cursor) return gap;
			return new Promise((resolve, reject) => {
				if (!here) watches.push({ resolve, reject });
			});
		}
		if (args.operation === "query") {
			// Conversation ids alone do not distinguish backends.
			const row = {
				conversation: "dm",
				kind: "dm",
				with: [
					{
						kind: "agent",
						principal: "p",
						agentId: here ? "local-agent" : "lead",
					},
				],
				newest: { seq: here ? 1 : seq, atMs: 100, author: "p", text: "Done", files: 0 },
				unread: here ? 1 : unread,
				lastReadSeq: here ? 0 : seq - unread,
			};
			return { answer: { answer: "recent", with: { items: [row] } } };
		}
	});
	if (menu) stops.push(followWorkListedRows(() => {}));
	const badge = vi.fn(async (_count: number | undefined) => {});
	stops.push(installAppIconBadge({ platform: "macos", setBadge: badge }));
	render(<ActivityRail onOpenSettings={vi.fn()} />);
	await act(() => vi.advanceTimersByTimeAsync(0));
	const work = screen.getByRole("button", {
		name: new RegExp(`^${t("work.title")}`),
	});
	return {
		counts(count: number) {
			expect([work.textContent, badge.mock.lastCall?.[0]]).toEqual([
				count ? String(count) : "",
				count || undefined,
			]);
		},
		async report(next: number | "unreachable") {
			await act(async () => {
				if (!watches.length) await vi.advanceTimersByTimeAsync(1_000);
				if (next !== "unreachable") {
					seq += Math.max(0, next - unread);
					unread = next;
				}
				for (const watch of watches.splice(0)) {
					if (next === "unreachable")
						watch.reject({ code: "team_unreachable" });
					else watch.resolve(gap);
				}
				await vi.advanceTimersByTimeAsync(0);
			});
		},
		async remove() {
			profiles.splice(1);
			await act(async () => useStore.setState({ sshHosts: [] }));
		},
	};
}

describe("Work unread messages outside Work", () => {
	it("counts a server's messages on the rail and app icon and clears both on a phone read", async () => {
		const { counts, report } = await spaces(0);
		counts(0);
		await report(2);
		expect(readWorkListedRows().waiting).toBe(1);
		counts(2);
		await report(0);
		expect(readWorkListedRows().waiting).toBe(0);
		counts(0);
	});

	it("counts each backend once across aliases and an open conversation, until the server is removed", async () => {
		useTeamUnread.setState({ agents: 1, unreadFrom: ["local-agent"] });
		const { counts, report, remove } = await spaces(2);
		counts(3);
		act(() => {
			useWindowSidebarStore.setState({ tab: "work" });
			stops.push(watchDirectConversations());
			const workspace = directConversations().workspaceOf("build");
			if (!workspace) throw new Error("Missing server");
			stops.push(workspace.client.watch(workspace.organization, () => {}));
			useAgentAttention.setState({ displayStates: { lead: "blocked" } });
		});
		counts(3);
		act(() => useAgentAttention.setState({ displayStates: {} }));
		await report("unreachable");
		// The rows keep their marks too, so the number can still be found.
		const marks = () =>
			directConversations()
				.getState()
				.rows.filter((row) => row.source.profile !== "local")
				.reduce((sum, row) => sum + row.unread, 0);
		expect(marks()).toBe(2);
		counts(3);
		await remove();
		expect(marks()).toBe(0);
		counts(1);
	});

	it.each([false, true])("counts an agent whose alerts are muted (%s) the same, here and on a server", async (muted) => {
		const { counts } = await spaces(2, true, muted);
		counts(2);
		act(() => {
			useStore.setState({
				agents: [...useStore.getState().agents, agentFixture({ id: "local-agent", notificationsMuted: muted || undefined })],
			});
			useTeamUnread.setState({ agents: 1, unreadFrom: ["local-agent"] });
		});
		counts(3);
	});

	it("leaves out a hidden conversation's unread words here and on a server until restored or updated", async () => {
		useTeamUnread.setState({
			agents: 1, unreadFrom: ["local-agent"],
			personal: new Map([[conversationKey("here", "dm"), { unread: 1, lastSeq: 1, agentId: "local-agent" }]]),
		});
		const { counts, report } = await spaces(2);
		counts(3);
		act(() => {
			for (const row of readWorkConversationList().rows)
				useWorkListChoices.setState((choices) => changeRow(choices, row, { operation: "hide" }));
		});
		expect(Object.keys(useWorkListChoices.getState().hidden)).toHaveLength(2);
		counts(0);
		expect(readWorkUnread().unreadFrom).toEqual([]);
		expect(readWorkListedRows().waiting).toBe(0);
		await report(3);
		expect(readWorkListedRows().waiting).toBe(1);
		expect(readWorkUnread().unreadFrom).toEqual(["lead"]);
		counts(3);
		const local = readWorkConversationList().rows.find((row) => row.direct?.source.profile === "local")!;
		act(() => useWorkListChoices.setState((choices) => changeRow(choices, local, { operation: "restore" })));
		counts(4);
		expect(readWorkListedRows().waiting).toBe(2);
	});

	it("counts an approval once while the hide choice is still saved", async () => {
		const { counts } = await spaces(1);
		const lead = readWorkConversationList().rows.find((row) => row.agent?.id === "lead")!;
		act(() => useWorkListChoices.setState((choices) => changeRow(choices, lead, { operation: "hide" })));
		counts(0);
		act(() => useAgentAttention.setState({ displayStates: { lead: "blocked" } }));
		expect(readWorkUnread().unreadFrom).toEqual(["lead"]);
		counts(1);
		act(() => useAgentAttention.setState({ displayStates: {} }));
		counts(0);
	});

	it("works without a menu bar item and applies only the other window's matching read mark", async () => {
		const { counts } = await spaces(2, false);
		counts(2);
		const read = (organization: string) =>
			act(() =>
				native.events.get("team:read-mark")?.({
					payload: {
						window: "other",
						value: { organization, conversation: "dm", seq: 3 },
					},
				}),
			);
		read("here");
		counts(2);
		read("there");
		counts(0);
		expect(readWorkListedRows().waiting).toBe(0);
	});

	it("keeps a local agent's approval separate from a server agent with the same id", async () => {
		const { counts } = await spaces(2);
		act(() => {
			useStore.setState({ agents: [agentFixture({ id: "lead" })] });
			useAgentAttention.setState({ displayStates: { lead: "blocked" } });
		});
		counts(3);
	});
});
