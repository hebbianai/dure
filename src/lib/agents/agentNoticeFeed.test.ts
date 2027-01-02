import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import type { notifyAgentEvent } from "@/lib/agents/agentAttentionNotifier";
import {
	installAgentNoticeFeed,
	noticeProfiles,
	noticeSenderAgentId,
	noticeServer,
	profilesOfBackend,
	showBackendNotice,
	trackedNoticeAlert,
} from "@/lib/agents/agentNoticeFeed";
import type {
	DureAgentNoticeEventV1,
	DureAgentNoticeV1,
} from "@/lib/ipc/dureAgentNotices";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import type {
	AgentNoticeAdmission,
	AgentNoticeReceipt,
	RelayedAgentNotice,
} from "@/lib/ipc/notifications";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { useStore } from "@/store";
import { currentLang, ensureLangLoaded, sentences, setLang, t } from "@/lib/i18n";
import { momentLabel } from "@/lib/ui/moment";
import { LANGUAGES } from "@/locales/languages";
import { testDureBackendProfile } from "@/test/dureBackendRouteFixtures";

type StoreState = ReturnType<typeof useStore.getState>;

const SUBSCRIBER = `s.${"b".repeat(32)}`;
const SERVER = "ssh-build";
/** The Host the server's backend runs on, as the app's catalog names it. */
const HOST = { boxId: `host-of-${SERVER}`, profileId: SERVER };

function notice(sender: DureAgentNoticeV1["sender"]): DureAgentNoticeV1 {
	return {
		kind: "notice",
		id: "n.7",
		text: "Tests pass",
		subscriber: SUBSCRIBER,
		sender,
		kept: null,
	};
}

const initial = useStore.getState();
afterEach(() =>
	useStore.setState({
		agents: initial.agents,
		sshHosts: initial.sshHosts,
		notifyPrefs: initial.notifyPrefs,
	}),
);

interface TestAgent {
	id: string;
	sessionId: string;
	/** The server's backend profile it runs on; this computer's when absent. */
	server?: string;
	notificationsMuted?: boolean;
}

function asAgents(agents: TestAgent[]): StoreState["agents"] {
	return agents.map(({ server, ...agent }) =>
		server === undefined
			? agent
			: {
					...agent,
					// The phone lists it by its Hmux session there.
					runtimeBinding: {
						runtime: "hmux_managed_v1",
						source: "ssh",
						hostId: `host-of-${server}`,
						backendProfileId: server,
						sessionId: `hmux-${agent.sessionId}`,
					},
				},
	) as unknown as StoreState["agents"];
}

function withAgents(agents: TestAgent[]) {
	useStore.setState({ agents: asAgents(agents) });
}

const shown = async () => ({
	agent: null,
	desktop: { status: "shown" as const },
	phone: { status: "not_sent" as const, reason: "unsupported" as const },
});

const admitted = async (
	_sender: string,
	_text: string,
): Promise<AgentNoticeAdmission> => ({ outcome: "admitted", notice: "a.1" });

function dependencies(serverName: string | null = null) {
	return {
		admit: vi.fn(admitted),
		notify: vi.fn(shown),
		answer: vi.fn(
			async (_profileId: string, _receipt: AgentNoticeReceipt) => {},
		),
		relay: vi.fn(
			async (_notice: RelayedAgentNotice): Promise<number | null> => null,
		),
		server: vi.fn(async () =>
			serverName === null ? null : { name: serverName, onHost: HOST },
		),
		profiles: vi.fn(async (profileId: string) => new Set([profileId])),
		wait: vi.fn(async (_ms: number) => {}),
	};
}

describe("noticeSenderAgentId", () => {
	it("names the app's agent by the backend's id, else by the session its key names", () => {
		withAgents([
			{ id: "agent-1", sessionId: "session-1" },
			{ id: "agent-2", sessionId: "session-2" },
		]);
		const from = (agentId: string, key: string) =>
			noticeSenderAgentId(new Set(["local"]), notice({ agentId, key, name: "x" }));
		expect(from("agent-1", "session-9")).toBe("agent-1");
		expect(from("agent-unknown", "session-2")).toBe("agent-2");
		expect(from("agent-unknown", "session-9")).toBeNull();
		expect(noticeSenderAgentId(new Set(["local"]), notice(null))).toBeNull();
		// Two agents on one session name neither.
		withAgents([
			{ id: "agent-1", sessionId: "session-1" },
			{ id: "agent-3", sessionId: "session-1" },
		]);
		expect(from("agent-unknown", "session-1")).toBeNull();
	});

	it("names only an agent of the backend the notice came from", () => {
		withAgents([
			{ id: "agent-here", sessionId: "session-here" },
			{ id: "agent-there", sessionId: "session-there", server: SERVER },
		]);
		const from = (profileId: string, agentId: string, key: string) =>
			noticeSenderAgentId(new Set([profileId]), notice({ agentId, key, name: "x" }));
		expect(from(SERVER, "agent-there", "x")).toBe("agent-there");
		expect(from(SERVER, "x", "session-there")).toBe("agent-there");
		// A server cannot name this computer's agents, nor this computer the
		// server's.
		expect(from(SERVER, "agent-here", "session-here")).toBeNull();
		expect(from("local", "agent-there", "session-there")).toBeNull();
		expect(from("ssh-other", "agent-there", "session-there")).toBeNull();
	});

	it("names an agent through any profile of the server's backend, so its mute holds in both feeds", () => {
		withAgents([
			{ id: "agent-1", sessionId: "s-1", server: "build" },
			{ id: "agent-2", sessionId: "s-2", server: "build-2" },
			{ id: "agent-vm", sessionId: "s-vm", server: "vm" },
			{ id: "agent-here", sessionId: "s-here" },
		]);
		const from = (agentId: string) =>
			noticeSenderAgentId(
				new Set(["build", "build-2"]),
				notice({ agentId, key: "x", name: "x" }),
			);
		expect(from("agent-1")).toBe("agent-1");
		expect(from("agent-2")).toBe("agent-2");
		expect(from("agent-vm")).toBeNull();
		expect(from("agent-here")).toBeNull();
	});
});

describe("profilesOfBackend", () => {
	const dialing = (id: string, host: string, port = 22) =>
		testDureBackendProfile(id, "ssh", {
			target: { source: "ssh", hostId: id, remote: { host, port, user: "dev" } },
		});
	const list = async () => [
		testDureBackendProfile("local", "local"),
		dialing("build", "10.0.0.5"),
		dialing("build-2", "10.0.0.5"),
		dialing("vm", "10.0.0.5", 2222),
		dialing("gpu", "10.0.0.6"),
	];

	it("is each profile that dials the same server, whatever a Host's entry says now", async () => {
		// The Host of `gpu` was edited to build's address: its profile still
		// dials its own server, whose agents build's can't name.
		useStore.setState({
			sshHosts: ["build", "gpu"].map((id) => ({
				id,
				name: id,
				host: "10.0.0.5",
				port: 22,
				user: "dev",
				auth: "auto",
			})),
		});
		expect(await profilesOfBackend("build", list)).toEqual(
			new Set(["build", "build-2"]),
		);
		expect(await profilesOfBackend("gpu", list)).toEqual(new Set(["gpu"]));
		expect(await profilesOfBackend("vm", list)).toEqual(new Set(["vm"]));
	});

	it("is that profile alone for this computer, an unknown one, or while they can't be read", async () => {
		expect(await profilesOfBackend("local", list)).toEqual(new Set(["local"]));
		expect(await profilesOfBackend("gone", list)).toEqual(new Set(["gone"]));
		const unreadable = async () => {
			throw new Error("unreadable");
		};
		expect(await profilesOfBackend("build", unreadable)).toEqual(
			new Set(["build"]),
		);
	});
});

describe("noticeProfiles", () => {
	it("is this computer's backend and each one this app's agents run on", () => {
		const state = (agents: TestAgent[]) => ({ agents: asAgents(agents) });
		expect(noticeProfiles(state([]))).toEqual(new Set(["local"]));
		expect(
			noticeProfiles(
				state([
					{ id: "a", sessionId: "s.a" },
					{ id: "b", sessionId: "s.b", server: SERVER },
					{ id: "c", sessionId: "s.c", server: SERVER },
					{ id: "d", sessionId: "s.d", server: "ssh-other" },
				]),
			),
		).toEqual(new Set(["local", SERVER, "ssh-other"]));
	});
});

describe("noticeServer", () => {
	const remote = { host: "10.0.0.5", port: 22, user: "dev" };
	const route =
		(source: "local" | "ssh") =>
		async (): Promise<DureBackendRouteAuthorityV1> => ({
			schemaVersion: 1,
			profileId: SERVER,
			revision: "r1",
			backend: { id: "b1", generation: "g1" },
			target:
				source === "local"
					? { source: "local", hostId: "local" }
					: { source: "ssh", hostId: "host-1", remote },
		});
	const withHostName = (name: string) =>
		useStore.setState({
			sshHosts: [
				{ id: "host-1", name, auth: "auto", ...remote },
			] as unknown as StoreState["sshHosts"],
		});

	it("is the person's name for the server, as the hub's one cleaning leaves it, and its Host", async () => {
		withHostName("build\u202Ebox\tQA\nsecond line");
		const clean = vi.fn(async (name: string) =>
			name === "build\u202Ebox\tQA\nsecond line" ? "buildboxQA" : null,
		);
		// The whole name goes to the cleaning, so the desktop's title and the
		// phone's "via …" read the same.
		await expect(noticeServer(SERVER, route("ssh"), clean)).resolves.toEqual({
			name: "buildboxQA",
			onHost: { boxId: "host-1", profileId: SERVER },
		});
		expect(clean).toHaveBeenCalledWith("build\u202Ebox\tQA\nsecond line");
		const nothing = vi.fn(async () => null);
		await expect(
			noticeServer(SERVER, route("ssh"), nothing),
		).resolves.toBeNull();
	});

	it("is none for a backend on this computer, and fails for a server no host names", async () => {
		withHostName("build box");
		const clean = vi.fn(async (name: string) => name);
		await expect(
			noticeServer(SERVER, route("local"), clean),
		).resolves.toBeNull();
		useStore.setState({ sshHosts: [] });
		await expect(noticeServer(SERVER, route("ssh"), clean)).rejects.toThrow(
			"client_backend_host_unmapped",
		);
		expect(clean).not.toHaveBeenCalled();
	});
});

describe("showBackendNotice", () => {
	it("shows the notice as today's message and answers under its subscriber", async () => {
		withAgents([{ id: "agent-1", sessionId: "session-1" }]);
		const local = dependencies();
		await showBackendNotice(
			"local",
			notice({ agentId: "agent-1", key: "session-1", name: "Builder" }),
			local,
		);
		expect(local.notify).toHaveBeenCalledWith(
			"agent-1",
			"message",
			"Tests pass",
			{ eventId: "notify:n.7" },
		);
		expect(local.answer).toHaveBeenCalledWith("local", {
			notice: "n.7",
			subscriber: SUBSCRIBER,
			status: "shown",
		});
		// This computer's backend raised its phones' part itself.
		expect(local.server).not.toHaveBeenCalled();
		expect(local.relay).not.toHaveBeenCalled();

		const muted = {
			...dependencies(),
			notify: vi.fn(async () => ({
				agent: null,
				desktop: { status: "not_sent" as const, reason: "muted" as const },
				phone: { status: "not_sent" as const, reason: "muted" as const },
			})),
		};
		await showBackendNotice("local", notice(null), muted);
		expect(muted.notify).toHaveBeenCalledWith(null, "message", "Tests pass", {
			eventId: "notify:n.7",
		});
		expect(muted.answer).toHaveBeenLastCalledWith("local", {
			notice: "n.7",
			subscriber: SUBSCRIBER,
			status: "not_sent",
			reason: "muted",
		});

		// An answer that fails is left to the backend's wait.
		const failing = {
			...dependencies(),
			answer: vi.fn(async () => {
				throw new Error("backend gone");
			}),
		};
		await expect(
			showBackendNotice("local", notice(null), failing),
		).resolves.toBeUndefined();

		// A notification that could not be shown is still answered.
		const broken = {
			...dependencies(),
			notify: vi.fn(async () => {
				throw new Error("no notification center");
			}),
		};
		await showBackendNotice("local", notice(null), broken);
		expect(broken.answer).toHaveBeenLastCalledWith("local", {
			notice: "n.7",
			subscriber: SUBSCRIBER,
			status: "failed",
			reason: "dispatch-failed",
		});

		// After the feed opened again, the answer goes under the new subscriber.
		const reopened = `s.${"c".repeat(32)}`;
		const again = dependencies();
		await showBackendNotice(
			"local",
			{ ...notice(null), subscriber: reopened },
			again,
		);
		expect(again.answer).toHaveBeenLastCalledWith("local", {
			notice: "n.7",
			subscriber: reopened,
			status: "shown",
		});
	});

	beforeAll(async () => {
		await Promise.all(LANGUAGES.map(({ id }) => ensureLangLoaded(id)));
	});

	it("keeps a listed agent’s own title and pane only for its individual stop", async () => {
		withAgents([{ id: "agent-1", sessionId: "session-1" }]);
		const sender = { agentId: "agent-1", key: "session-1", name: "Builder" };
		const target = dependencies();
		const limit = { count: 1, account: "This account", window: "usage" } as const;
		const why = t("notifications.limit.unknownReset", { account: t("notifications.limit.thisAccount") });
		await showBackendNotice("local", { ...notice(sender), limit }, target);
		expect(target.notify).toHaveBeenLastCalledWith("agent-1", "message",
			sentences([t("notifications.limit.stoppedOne"), why]), {
				eventId: "notify:n.7",
				track: { kind: "limit", eventId: "notify:n.7", agentId: "agent-1", waiting: false },
			});
		await showBackendNotice("local", { ...notice(sender), limit: { ...limit, count: 2 } }, target);
		expect(target.notify).toHaveBeenLastCalledWith(null, "message", why, {
			eventId: "notify:n.7", workTitle: t("notifications.limit.stoppedMany", { count: 2 }),
		});
	});

	it.each(LANGUAGES)("delivers the local reset, named agent and group outcomes in $id", async ({ id }) => {
		const previous = currentLang();
		setLang(id);
		try {
			const reset = Date.now() + 4 * 86400000;
			const target = dependencies();
			const base = notice({ agentId: "unlisted", name: "Builder", project: "Tools", key: "agent-seat" });
			const scoped = {
				account: "Work", window: "weekly", resetsAtMs: reset,
				scope: { kind: "model", name: "Fable" },
			} as const;
			const why = t("work.new.modelLimited", {
				selected: "Work", limit: t("work.new.weeklyLimit"), scope: "Fable", reset: momentLabel(reset, Date.now()),
			});
			for (const [count, waiting, last] of [
				[1, 0, t("notifications.limit.waitOne")],
				[1, 1, t("notifications.limit.resumeOne")],
				[5, 0, t("notifications.limit.waitMany")],
				[5, 1, t("notifications.limit.mixedOne")],
				[5, 2, t("notifications.limit.mixedMany", { waiting: 2 })],
				[5, 5, t("notifications.limit.resumeMany")],
			] as const) {
				await showBackendNotice("local", { ...base, limit: { ...scoped, count, waiting } }, target);
				const workTitle = count === 1
					? "Builder · Tools" : t("notifications.limit.stoppedMany", { count });
				const body = count === 1 ? [t("notifications.limit.stoppedOne"), why, last] : [why, last];
				expect(target.notify).toHaveBeenLastCalledWith(null, "message", sentences(body), {
					eventId: "notify:n.7", workTitle,
				});
			}
			await showBackendNotice("local", { ...base, limit: { count: 2, window: "usage", account: "Work" } }, target);
			expect(target.notify).toHaveBeenLastCalledWith(null, "message",
				t("notifications.limit.unknownReset", { account: "Work" }), {
					eventId: "notify:n.7", workTitle: t("notifications.limit.stoppedMany", { count: 2 }),
				});
		} finally {
			setLang(previous);
		}
	});

	it("tells the notifier where a kept notice is, and answers what it did with it", async () => {
		withAgents([
			{ id: "agent-1", sessionId: "session-1" },
			{ id: "agent-there", sessionId: "session-there", server: SERVER },
		]);
		const place = {
			organization: "org-1",
			conversation: `cnv-${"a".repeat(32)}`,
		};
		const kept = {
			...notice({ agentId: "agent-1", key: "session-1", name: "Builder" }),
			id: `${place.conversation}:3`,
			kept: place,
		};
		const inView = async () => ({
			agent: null,
			desktop: { status: "not_sent" as const, reason: "visible" as const },
			phone: { status: "not_sent" as const, reason: "unsupported" as const },
		});
		const looking = { ...dependencies(), notify: vi.fn(inView) };
		await showBackendNotice("local", kept, looking);
		expect(looking.notify).toHaveBeenCalledWith(
			"agent-1",
			"message",
			"Tests pass",
			{ eventId: `notify:${kept.id}`, kept: place },
		);
		expect(looking.answer).toHaveBeenCalledWith("local", {
			notice: kept.id,
			subscriber: SUBSCRIBER,
			status: "not_sent",
			reason: "visible",
		});

		for (const [summaryCount, body] of [
			[1, t("notifications.agentMessage.summaryOne")],
			[3, t("notifications.agentMessage.summaryMany", { count: 3 })],
		] as const) {
			await showBackendNotice("local", { ...kept, summaryCount }, looking);
			expect(looking.notify).toHaveBeenLastCalledWith(
				"agent-1", "message", body, { eventId: `notify:${kept.id}`, kept: place },
			);
		}

		// A server's still goes to this computer's phones.
		const there = { ...dependencies("build box"), notify: vi.fn(inView) };
		await showBackendNotice(
			SERVER,
			{
				...kept,
				sender: { agentId: "agent-there", key: "session-there", name: "Builder" },
			},
			there,
		);
		expect(there.relay).toHaveBeenCalledTimes(1);
		expect(there.answer).toHaveBeenCalledWith(
			SERVER,
			expect.objectContaining({ status: "not_sent", reason: "visible" }),
		);
	});

	it("answers a server's notice to that server and hands an agent's to this computer's phones", async () => {
		withAgents([
			{ id: "agent-there", sessionId: "session-there", server: SERVER },
		]);
		const remote = dependencies("build box");
		await showBackendNotice(
			SERVER,
			// The key the server claims is not what goes: the app's own for its
			// agent does.
			notice({ agentId: "agent-there", key: "claimed-key", name: "Builder" }),
			remote,
		);
		expect(remote.notify).toHaveBeenCalledWith(
			"agent-there",
			"message",
			"Tests pass",
			{ eventId: "notify:n.7", server: "build box" },
		);
		expect(remote.answer).toHaveBeenCalledWith(SERVER, {
			notice: "n.7",
			subscriber: SUBSCRIBER,
			status: "shown",
		});
		expect(remote.server).toHaveBeenCalledWith(SERVER);
		expect(remote.relay.mock.calls).toEqual([
			[
				{
					server: "build box",
					notice: "n.7",
					key: "hmux-session-there",
					text: "Tests pass",
					// Its own phone hub may have told a phone already.
					onHost: { boxId: `host-of-${SERVER}`, profileId: SERVER },
				},
			],
		]);
	});

	it("names the server a Chat agent of no project here runs on, by its backend", async () => {
		const [agent] = asAgents([
			{ id: "agent-there", sessionId: "session-there", server: SERVER },
		]);
		useStore.setState({
			agents: [
				{
					...agent,
					projectId: agent.id,
					runtimeBinding: undefined,
					interactionProfile: {
						schemaVersion: 1,
						kind: "structured_protocol",
						backendProfileId: SERVER,
						interactionSessionId: "interaction-there",
					},
				},
			],
		});
		const remote = dependencies("build box");
		await showBackendNotice(
			SERVER,
			notice({ agentId: "agent-there", key: "claimed-key", name: "Builder" }),
			remote,
		);
		expect(remote.relay.mock.calls.map(([request]) => request.onHost)).toEqual([HOST]);
	});

	it("hands an answer to this computer's phones only when nobody looks at its agent (#3242)", async () => {
		withAgents([{ id: "agent-there", sessionId: "session-there", server: SERVER }]);
		const from = { agentId: "agent-there", key: "session-there", name: "x" };
		const visible = { status: "not_sent" as const, reason: "visible" as const };
		for (const [id, desktop, relays] of [
			["t.1", visible, 0],
			["t.2", { status: "shown" as const }, 1],
			// Another notice goes to them either way.
			["n.1", visible, 1],
		] as const) {
			const feed = dependencies("Build");
			const notify = vi.fn(async (..._: Parameters<typeof notifyAgentEvent>) => ({
				...(await shown()),
				desktop,
			}));
			await showBackendNotice(SERVER, { ...notice(from), id }, { ...feed, notify });
			expect(notify.mock.calls[0][3]?.inPane).toBe(id.startsWith("t.") || undefined);
			expect(feed.answer).toHaveBeenCalledOnce();
			expect(feed.relay).toHaveBeenCalledTimes(relays);
		}
	});

	it("relays the group count from the feed, never from the sentence", async () => {
		withAgents([{ id: "agent-there", sessionId: "session-there", server: SERVER }]);
		const remote = dependencies("build box");
		const message = {
			...notice({ agentId: "agent-there", key: "claimed-key", name: "Builder" }),
			text: "2 agents stopped. Studio is at its usage limit.",
		};
		const group = { count: 2, window: "usage", account: "Studio" } as const;
		await showBackendNotice(SERVER, message, remote);
		await showBackendNotice(SERVER, { ...message, limit: { ...group, count: 1 } }, remote);
		await showBackendNotice(SERVER, { ...message, limit: group }, remote);
		expect(remote.relay.mock.calls.map(([request]) => request.limitCount)).toEqual([undefined, undefined, 2]);
		expect(remote.relay.mock.calls[2][0]).toMatchObject({ text: message.text, key: "hmux-session-there" });
		// The facts go as the feed gave them, for one agent and a group.
		expect(remote.relay.mock.calls.map(([request]) => request.limit)).toEqual([
			undefined,
			{ ...group, count: 1 },
			group,
		]);
	});

	it("hands the phones only what they would take", async () => {
		withAgents([
			{ id: "agent-there", sessionId: "session-there", server: SERVER },
			{
				id: "agent-quiet",
				sessionId: "session-quiet",
				server: SERVER,
				notificationsMuted: true,
			},
			{ id: "agent-elsewhere", sessionId: "session-else", server: "ssh-other" },
		]);
		const relayedFor = async (sender: DureAgentNoticeV1["sender"]) => {
			const sent = dependencies("build box");
			await showBackendNotice(SERVER, notice(sender), sent);
			return sent;
		};
		// An agent of another server, or one this app does not list.
		for (const agentId of ["agent-elsewhere", "agent-unknown"]) {
			const sent = await relayedFor({
				agentId,
				key: "session-else",
				name: "x",
			});
			expect(sent.relay).not.toHaveBeenCalled();
		}
		// A muted agent's.
		const muted = await relayedFor({
			agentId: "agent-quiet",
			key: "session-quiet",
			name: "x",
		});
		expect(muted.relay).not.toHaveBeenCalled();
		// While the person keeps agents' messages, or every notification, off.
		for (const off of [{ agentMessage: false }, { enabled: false }]) {
			useStore.setState({ notifyPrefs: { ...initial.notifyPrefs, ...off } });
			const sent = await relayedFor({
				agentId: "agent-there",
				key: "x",
				name: "x",
			});
			expect(sent.relay).not.toHaveBeenCalled();
			expect(sent.answer).toHaveBeenCalled();
		}
	});

	it("keeps switched-off command messages on the desktop and hands on another server's", async () => {
		const feed = dependencies("build box");
		await showBackendNotice(SERVER, notice(null), feed);
		useStore.getState().setNotifyPrefs({ commandMessagesOff: [SERVER] });
		await showBackendNotice(SERVER, { ...notice(null), id: "n.8" }, feed);
		expect(feed.notify).toHaveBeenLastCalledWith(null, "message", "Tests pass", {
			eventId: "notify:n.8", server: "build box",
		});
		const other = dependencies("GPU");
		await showBackendNotice("gpu", notice(null), other);
		expect(other.relay).toHaveBeenCalledTimes(1);
		expect(feed.relay.mock.calls.map(([sent]) => sent.notice)).toEqual(["n.7"]);
	});

	it("checks command messages again before a retry", async () => {
		const feed = dependencies("build box");
		feed.relay.mockResolvedValueOnce(20_000);
		feed.wait.mockImplementation(async () => {
			useStore.getState().setNotifyPrefs({ commandMessagesOff: [SERVER] });
		});
		await showBackendNotice(SERVER, notice(null), feed);
		expect(feed.wait).toHaveBeenCalledOnce();
		expect(feed.relay).toHaveBeenCalledOnce();
	});

	it("also holds command messages from a second Host added to the same backend", async () => {
		useStore.getState().setNotifyPrefs({ commandMessagesOff: [SERVER] });
		const feed = dependencies("alias");
		feed.profiles.mockResolvedValue(new Set([SERVER, "alias"]));
		await showBackendNotice("alias", notice(null), feed);
		expect(feed.relay).not.toHaveBeenCalled();
	});

	it("holds only command messages, never an agent's message, question or limit", async () => {
		withAgents([{ id: "agent-there", sessionId: "session-there", server: SERVER }]);
		useStore.getState().setNotifyPrefs({ commandMessagesOff: [SERVER] });
		const feed = dependencies("build box");
		const agent = notice({ agentId: "agent-there", key: "claimed-key", name: "Builder" });
		await showBackendNotice(SERVER, notice(null), feed);
		await showBackendNotice(SERVER, { ...agent, id: "n.8" }, feed);
		await showBackendNotice(SERVER, {
			...agent, id: "n.9", text: "Which build?",
			kept: { organization: "org-1", conversation: `cnv-${"a".repeat(32)}` },
		}, feed);
		await showBackendNotice(SERVER, {
			...agent, id: "n.10", limit: { count: 2, window: "usage", account: "Studio" },
		}, feed);
		expect(feed.relay.mock.calls.map(([sent]) => sent.notice)).toEqual(["n.8", "n.9", "n.10"]);
	});

	it("hands on a command's notice under its server alone, and only while messages are on", async () => {
		// Nobody sent it: it names no agent, and goes with the server's Host,
		// whose own phone hub may have told a phone already.
		const command = dependencies("build box");
		await showBackendNotice(SERVER, notice(null), command);
		expect(command.relay.mock.calls).toEqual([
			[{ server: "build box", notice: "n.7", text: "Tests pass", onHost: HOST }],
		]);
		// Its desktop title names the server.
		expect(command.notify).toHaveBeenCalledWith(null, "message", "Tests pass", {
			eventId: "notify:n.7",
			server: "build box",
		});
		// A kept notice, a limit's or a summary's is an agent's, whatever its
		// sender reads as.
		for (const more of [
			{ kept: { organization: "org-1", conversation: `cnv-${"a".repeat(32)}` } },
			{ limit: { count: 2, window: "usage", account: "Studio" } as const },
			{ summaryCount: 2 },
		]) {
			const sent = dependencies("build box");
			await showBackendNotice(SERVER, { ...notice(null), ...more }, sent);
			expect(sent.relay).not.toHaveBeenCalled();
		}
		// This computer's own command is its backend's to send.
		const own = dependencies(null);
		await showBackendNotice("local", notice(null), own);
		expect(own.relay).not.toHaveBeenCalled();
		// Off, or turned off while a rate-limited relay waits: not handed on.
		const waiting = dependencies("build box");
		waiting.relay.mockResolvedValue(20_000);
		waiting.wait.mockImplementation(async () => {
			useStore.setState({
				notifyPrefs: { ...initial.notifyPrefs, agentMessage: false },
			});
		});
		await showBackendNotice(SERVER, notice(null), waiting);
		expect(waiting.relay).toHaveBeenCalledTimes(1);
		const off = dependencies("build box");
		await showBackendNotice(SERVER, notice(null), off);
		expect(off.relay).not.toHaveBeenCalled();
	});

	it("hands on a command's notice from each feed of a server saved as two Hosts", async () => {
		// This window follows both feeds of the one backend, and each tells the
		// same notice under its own Host's name. Either may be the only one
		// that is open, so each hands it on: this computer's backend takes a
		// command's notice once, by its id.
		const OTHER = "ssh-build-alt";
		const relays: RelayedAgentNotice[] = [];
		for (const [profileId, name] of [
			[OTHER, "build box (alt)"],
			[SERVER, "build box"],
		] as const) {
			const feed = dependencies(name);
			feed.profiles.mockImplementation(async () => new Set([SERVER, OTHER]));
			await showBackendNotice(profileId, notice(null), feed);
			relays.push(...feed.relay.mock.calls.map(([relayed]) => relayed));
		}
		expect(relays).toEqual([
			{ server: "build box (alt)", notice: "n.7", text: "Tests pass", onHost: HOST },
			{ server: "build box", notice: "n.7", text: "Tests pass", onHost: HOST },
		]);
	});

	it("tries a rate-limited relay again after the wait the backend asks, a few times at most", async () => {
		withAgents([
			{ id: "agent-there", sessionId: "session-there", server: SERVER },
		]);
		const from = { agentId: "agent-there", key: "x", name: "x" };
		const twice = dependencies("build box");
		twice.relay
			.mockResolvedValueOnce(20_000)
			.mockResolvedValueOnce(250)
			.mockResolvedValueOnce(null);
		await showBackendNotice(SERVER, notice(from), twice);
		expect(twice.relay).toHaveBeenCalledTimes(3);
		expect(twice.wait.mock.calls).toEqual([[20_000], [1_000]]);

		const always = dependencies("build box");
		always.relay.mockResolvedValue(600_000);
		await showBackendNotice(SERVER, notice(from), always);
		expect(always.relay).toHaveBeenCalledTimes(4);
		expect(always.wait.mock.calls).toEqual([[60_000], [60_000], [60_000]]);

		// Turned off while it waits: not tried again.
		const stopped = dependencies("build box");
		stopped.relay.mockResolvedValue(20_000);
		stopped.wait.mockImplementation(async () => {
			useStore.setState({
				notifyPrefs: { ...initial.notifyPrefs, agentMessage: false },
			});
		});
		await showBackendNotice(SERVER, notice(from), stopped);
		expect(stopped.relay).toHaveBeenCalledTimes(1);
	});

	it("reads the agent, its key and its mute again before each try", async () => {
		const from = { agentId: "agent-there", key: "x", name: "x" };
		const again = (change: (agents: TestAgent[]) => TestAgent[]) => {
			const agents: TestAgent[] = [
				{ id: "agent-there", sessionId: "session-there", server: SERVER },
			];
			withAgents(agents);
			const sent = dependencies("build box");
			sent.relay.mockResolvedValue(20_000);
			sent.wait.mockImplementation(async () => withAgents(change(agents)));
			return sent;
		};
		const muted = again((agents) =>
			agents.map((agent) => ({ ...agent, notificationsMuted: true })),
		);
		await showBackendNotice(SERVER, notice(from), muted);
		const removed = again(() => []);
		await showBackendNotice(SERVER, notice(from), removed);
		const moved = again((agents) =>
			agents.map((agent) => ({ ...agent, server: "ssh-other" })),
		);
		await showBackendNotice(SERVER, notice(from), moved);
		for (const stopped of [muted, removed, moved]) {
			expect(stopped.relay).toHaveBeenCalledTimes(1);
		}
		// A new seat goes under its new key.
		const rekeyed = again((agents) =>
			agents.map((agent) => ({ ...agent, sessionId: "session-new" })),
		);
		rekeyed.relay.mockResolvedValueOnce(20_000).mockResolvedValueOnce(null);
		await showBackendNotice(SERVER, notice(from), rekeyed);
		expect(rekeyed.relay.mock.calls.map(([relayed]) => relayed.key)).toEqual([
			"hmux-session-there",
			"hmux-session-new",
		]);
	});

	it("answers the server without waiting for its relay", async () => {
		withAgents([
			{ id: "agent-there", sessionId: "session-there", server: SERVER },
		]);
		const stuck = dependencies("build box");
		stuck.relay.mockImplementation(() => new Promise(() => {}));
		void showBackendNotice(
			SERVER,
			notice({ agentId: "agent-there", key: "x", name: "x" }),
			stuck,
		);
		await vi.waitFor(() =>
			expect(stuck.answer).toHaveBeenCalledWith(
				SERVER,
				expect.objectContaining({ status: "shown" }),
			),
		);
		expect(stuck.relay).toHaveBeenCalledTimes(1);
	});

	it("still answers the server when its notice cannot reach the phones", async () => {
		withAgents([
			{ id: "agent-there", sessionId: "session-there", server: SERVER },
		]);
		const from = { agentId: "agent-there", key: "x", name: "x" };
		const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
		// A backend on this computer that is not its own has no server name.
		const unnamed = dependencies(null);
		await showBackendNotice("local-dev", notice(from), unnamed);
		expect(unnamed.relay).not.toHaveBeenCalled();
		expect(unnamed.answer).toHaveBeenCalledWith(
			"local-dev",
			expect.objectContaining({ status: "shown" }),
		);

		const refused = {
			...dependencies("build box"),
			relay: vi.fn(
				async (_notice: RelayedAgentNotice): Promise<number | null> => {
					throw "phone_hub_notice_origin_refused";
				},
			),
		};
		await showBackendNotice(SERVER, notice(from), refused);
		const unmapped = {
			...dependencies(),
			server: vi.fn(async (): Promise<null> => {
				throw new Error("client_backend_host_unmapped");
			}),
		};
		await showBackendNotice(SERVER, notice(from), unmapped);
		expect(unmapped.relay).not.toHaveBeenCalled();
		expect(unmapped.notify).toHaveBeenCalledWith(
			"agent-there",
			"message",
			"Tests pass",
			{ eventId: "notify:n.7" },
		);
		for (const sent of [refused, unmapped]) {
			expect(sent.answer).toHaveBeenCalledWith(
				SERVER,
				expect.objectContaining({ status: "shown" }),
			);
		}
		// The log names a code at most, never the text.
		expect(warn.mock.calls.map((call) => call[1])).toEqual([
			"phone_hub_notice_origin_refused",
			"relay-failed",
		]);
		expect(JSON.stringify(warn.mock.calls)).not.toContain("Tests pass");
		warn.mockRestore();
	});
});

describe("a server's notices and the app's own admission", () => {
	const refusedAs = { status: "not_sent", reason: "rate_limited" };

	it("shows a followed server's notices only within the app's budget for that server", async () => {
		withAgents([
			{ id: "agent-there", sessionId: "session-there", server: SERVER },
		]);
		const sent = dependencies("build box");
		// One sender's budget, as the app's admission keeps it: 3 at once.
		let left = 3;
		sent.admit.mockImplementation(async () =>
			left-- > 0
				? { outcome: "admitted", notice: "a.1" }
				: { outcome: "rate_limited", retryAfterMs: 20_000 },
		);
		for (let index = 0; index < 10; index++) {
			await showBackendNotice(
				SERVER,
				{
					...notice({ agentId: "agent-there", key: "x", name: "x" }),
					id: `n.${index}`,
				},
				sent,
			);
		}
		expect(sent.admit.mock.calls.map(([sender]) => sender)).toEqual(
			Array(10).fill(`server:${SERVER}`),
		);
		expect(sent.admit).toHaveBeenCalledWith(`server:${SERVER}`, "Tests pass");
		expect(sent.notify).toHaveBeenCalledTimes(3);
		expect(sent.relay).toHaveBeenCalledTimes(3);
		const answers = sent.answer.mock.calls.map(([, receipt]) => receipt.status);
		expect(answers.filter((status) => status === "shown")).toHaveLength(3);
		expect(sent.answer).toHaveBeenLastCalledWith(SERVER, {
			notice: "n.9",
			subscriber: SUBSCRIBER,
			...refusedAs,
		});
	});

	it("does not show or hand on a notice whose text the app's rules refuse, nor one it could not check", async () => {
		withAgents([
			{ id: "agent-there", sessionId: "session-there", server: SERVER },
		]);
		for (const admit of [
			async (): Promise<AgentNoticeAdmission> => ({
				outcome: "invalid",
				reason: "format_character",
			}),
			async (): Promise<AgentNoticeAdmission> => {
				throw new Error("no admission");
			},
		]) {
			const sent = { ...dependencies("build box"), admit: vi.fn(admit) };
			await showBackendNotice(
				SERVER,
				notice({ agentId: "agent-there", key: "x", name: "x" }),
				sent,
			);
			expect(sent.notify).not.toHaveBeenCalled();
			expect(sent.relay).not.toHaveBeenCalled();
			expect(sent.answer).toHaveBeenCalledWith(SERVER, {
				notice: "n.7",
				subscriber: SUBSCRIBER,
				...refusedAs,
			});
		}
	});

	it("leaves this computer's own backend's notices as they were", async () => {
		const local = dependencies();
		await showBackendNotice("local", notice(null), local);
		expect(local.admit).not.toHaveBeenCalled();
		expect(local.notify).toHaveBeenCalledTimes(1);
		expect(local.answer).toHaveBeenCalledWith(
			"local",
			expect.objectContaining({ status: "shown" }),
		);
	});
});

describe("installAgentNoticeFeed", () => {
	it("follows a remembered Work server with no agent on the desktop until Work forgets it", async () => {
		withAgents([]);
		const work = directConversations();
		const close = vi.fn(async () => {});
		const subscribe = vi.fn(async () => ({ close }));
		const stop = installAgentNoticeFeed(undefined, subscribe, undefined, () => () => {});
		try {
			expect(subscribe).toHaveBeenCalledTimes(1);
			work.setSources([{ profile: "local" }, { profile: SERVER, server: "Build" }]);
			await vi.waitFor(() => expect(subscribe).toHaveBeenCalledWith(SERVER, expect.any(Function)));
			work.setSources([{ profile: "local" }]);
			expect(close).toHaveBeenCalledTimes(1);
		} finally {
			stop();
			work.setSources([]);
		}
	});

	it("follows this computer's backend and each server this app's agents run on, and shows each notice it is told", async () => {
		withAgents([{ id: "agent-there", sessionId: "s.1", server: SERVER }]);
		const deliver = new Map<string, (event: DureAgentNoticeEventV1) => void>();
		const subscribe = vi.fn(
			async (
				profileId: string,
				onEvent: (event: DureAgentNoticeEventV1) => void,
			) => {
				deliver.set(profileId, onEvent);
				return { close: async () => {} };
			},
		);
		const seen: [string, DureAgentNoticeV1][] = [];
		const servers = { opened: vi.fn(), withdraw: vi.fn() };
		const stopViews = vi.fn();
		const followViews = vi.fn(() => stopViews);
		const stop = installAgentNoticeFeed(
			servers,
			subscribe,
			async (profileId, next) => {
				seen.push([profileId, next]);
			},
			followViews,
		);
		// It hears what each window shows while it runs.
		expect(followViews).toHaveBeenCalledTimes(1);
		await vi.waitFor(() => expect(deliver.size).toBe(2));
		expect([...deliver.keys()].sort()).toEqual(["local", SERVER]);
		deliver.get("local")?.(notice(null));
		deliver.get(SERVER)?.({ kind: "resync" });
		deliver.get(SERVER)?.({ ...notice(null), id: "n.8" });
		expect(seen).toEqual([
			["local", notice(null)],
			[SERVER, { ...notice(null), id: "n.8" }],
		]);
		// A server's own phone hub is told of its connection, never this
		// computer's.
		expect(servers.opened.mock.calls).toEqual([[SERVER]]);
		expect(servers.withdraw).not.toHaveBeenCalled();
		expect(stopViews).not.toHaveBeenCalled();
		stop();
		expect(servers.withdraw.mock.calls).toEqual([[SERVER]]);
		expect(stopViews).toHaveBeenCalledTimes(1);
	});
});

describe("trackedNoticeAlert and showBackendNotice tracking", () => {
	it("maps kept, summary, answer and single-agent limit notices for withdrawal and skips untrackable ones", () => {
		const local = new Set(["local"]);
		const sender = { agentId: "agent-1", key: "session-1", name: "Builder" };
		expect(
			trackedNoticeAlert(local, "agent-1", {
				...notice(sender),
				id: "cnv-1:4",
				kept: { organization: "org-1", conversation: "cnv-1", seq: 4 },
			}),
		).toEqual({
			kind: "kept",
			eventId: "notify:cnv-1:4",
			profiles: local,
			organization: "org-1",
			conversation: "cnv-1",
			seq: 4,
		});
		expect(
			trackedNoticeAlert(local, "agent-1", {
				...notice(sender),
				id: "cnv-1:4",
				kept: { organization: "org-1", conversation: "cnv-1", seq: 4 },
				summaryCount: 3,
			}),
		).toEqual({
			kind: "summary",
			eventId: "notify:cnv-1:4",
			profiles: local,
			organization: "org-1",
			conversation: "cnv-1",
			seq: 4,
		});
		expect(
			trackedNoticeAlert(local, "agent-1", {
				...notice(sender),
				id: `t.${"a".repeat(32)}`,
				turn: { terminalEpoch: "epoch-1", turns: 2 },
			}),
		).toEqual({
			kind: "answer",
			eventId: `notify:t.${"a".repeat(32)}`,
			agentId: "agent-1",
			terminalEpoch: "epoch-1",
			turns: 2,
		});
		expect(
			trackedNoticeAlert(local, "agent-1", {
				...notice(sender),
				limit: { count: 1, account: "Work", window: "usage" },
			}),
		).toEqual({
			kind: "limit",
			eventId: "notify:n.7",
			agentId: "agent-1",
			waiting: false,
		});
		// Command notices, multi-agent limits, and answer notices without a turn are not tracked.
		expect(trackedNoticeAlert(local, null, notice(null))).toBeUndefined();
		expect(
			trackedNoticeAlert(local, "agent-1", {
				...notice(sender),
				limit: { count: 2, account: "Work", window: "usage" },
			}),
		).toBeUndefined();
		expect(
			trackedNoticeAlert(local, "agent-1", {
				...notice(sender),
				id: `t.${"b".repeat(32)}`,
			}),
		).toBeUndefined();
	});

	it("passes tracking metadata into notify and never forwards turn into phone relays", async () => {
		withAgents([
			{ id: "agent-1", sessionId: "session-1" },
			{ id: "agent-there", sessionId: "session-there", server: SERVER },
		]);
		const keptNotice: DureAgentNoticeV1 = {
			...notice({ agentId: "agent-1", key: "session-1", name: "Builder" }),
			id: "cnv-1:5",
			kept: { organization: "org-1", conversation: "cnv-1", seq: 5 },
		};
		const localFeed = dependencies();
		await showBackendNotice("local", keptNotice, localFeed);
		expect(localFeed.notify).toHaveBeenCalledWith(
			"agent-1",
			"message",
			"Tests pass",
			{
				eventId: "notify:cnv-1:5",
				kept: { organization: "org-1", conversation: "cnv-1" },
				track: {
					kind: "kept",
					eventId: "notify:cnv-1:5",
					profiles: new Set(["local"]),
					organization: "org-1",
					conversation: "cnv-1",
					seq: 5,
				},
			},
		);

		const remoteAnswer: DureAgentNoticeV1 = {
			...notice({ agentId: "agent-there", key: "session-there", name: "Builder" }),
			id: `t.${"c".repeat(32)}`,
			turn: { terminalEpoch: "remote-epoch", turns: 3 },
		};
		const remoteFeed = dependencies("build box");
		await showBackendNotice(SERVER, remoteAnswer, remoteFeed);
		expect(remoteFeed.notify).toHaveBeenCalledWith(
			"agent-there",
			"message",
			"Tests pass",
			expect.objectContaining({
				inPane: true,
				track: {
					kind: "answer",
					eventId: `notify:t.${"c".repeat(32)}`,
					agentId: "agent-there",
					terminalEpoch: "remote-epoch",
					turns: 3,
				},
			}),
		);
		expect(remoteFeed.relay).toHaveBeenCalledTimes(1);
		expect(remoteFeed.relay.mock.calls[0][0]).not.toHaveProperty("turn");

		// A remote answer notice naming a local-only agent never tracks against local read marks.
		const spoofedRemote: DureAgentNoticeV1 = {
			...notice({ agentId: "agent-1", key: "session-1", name: "Builder" }),
			id: `t.${"d".repeat(32)}`,
			turn: { terminalEpoch: "local-epoch", turns: 1 },
		};
		const spoofedFeed = dependencies("build box");
		await showBackendNotice(SERVER, spoofedRemote, spoofedFeed);
		expect(spoofedFeed.notify).toHaveBeenCalledWith(
			null,
			"message",
			"Tests pass",
			expect.not.objectContaining({ track: expect.anything() }),
		);
	});
});
