import { afterEach, describe, expect, it, vi } from "vitest";
import {
	installAgentNoticeFeed,
	noticeProfiles,
	noticeSenderAgentId,
	noticeServerName,
	showBackendNotice,
} from "@/lib/agents/agentNoticeFeed";
import type {
	DureAgentNoticeEventV1,
	DureAgentNoticeV1,
} from "@/lib/ipc/dureAgentNotices";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { useStore } from "@/store";

type StoreState = ReturnType<typeof useStore.getState>;

const SUBSCRIBER = `s.${"b".repeat(32)}`;
const SERVER = "ssh-build";

function notice(sender: DureAgentNoticeV1["sender"]): DureAgentNoticeV1 {
	return {
		kind: "notice",
		id: "n.7",
		text: "Tests pass",
		subscriber: SUBSCRIBER,
		sender,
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

function dependencies(serverName: string | null = null) {
	return {
		notify: vi.fn(shown),
		answer: vi.fn(async () => {}),
		relay: vi.fn(async (): Promise<number | null> => null),
		serverName: vi.fn(async () => serverName),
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
			noticeSenderAgentId("local", notice({ agentId, key, name: "x" }));
		expect(from("agent-1", "session-9")).toBe("agent-1");
		expect(from("agent-unknown", "session-2")).toBe("agent-2");
		expect(from("agent-unknown", "session-9")).toBeNull();
		expect(noticeSenderAgentId("local", notice(null))).toBeNull();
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
			noticeSenderAgentId(profileId, notice({ agentId, key, name: "x" }));
		expect(from(SERVER, "agent-there", "x")).toBe("agent-there");
		expect(from(SERVER, "x", "session-there")).toBe("agent-there");
		// A server cannot name this computer's agents, nor this computer the
		// server's.
		expect(from(SERVER, "agent-here", "session-here")).toBeNull();
		expect(from("local", "agent-there", "session-there")).toBeNull();
		expect(from("ssh-other", "agent-there", "session-there")).toBeNull();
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

describe("noticeServerName", () => {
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

	it("is the person's name for the server, on one line the hub takes", async () => {
		withHostName("  build box  ");
		await expect(noticeServerName(SERVER, route("ssh"))).resolves.toBe(
			"build box",
		);
		withHostName("build box\nsecond line");
		await expect(noticeServerName(SERVER, route("ssh"))).resolves.toBe(
			"build box",
		);
		// Cut at 64 code points, not 64 UTF-16 units.
		withHostName(`${"서".repeat(60)}${"😀".repeat(10)}`);
		const cut = await noticeServerName(SERVER, route("ssh"));
		expect(Array.from(cut ?? "")).toHaveLength(64);
		expect(cut).toBe(`${"서".repeat(60)}${"😀".repeat(4)}`);
		withHostName("   \nbuild box");
		await expect(noticeServerName(SERVER, route("ssh"))).resolves.toBeNull();
	});

	it("is none for a backend on this computer, and fails for a server no host names", async () => {
		withHostName("build box");
		await expect(noticeServerName(SERVER, route("local"))).resolves.toBeNull();
		useStore.setState({ sshHosts: [] });
		await expect(noticeServerName(SERVER, route("ssh"))).rejects.toThrow(
			"client_backend_host_unmapped",
		);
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
		expect(local.serverName).not.toHaveBeenCalled();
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
		expect(remote.serverName).toHaveBeenCalledWith(SERVER);
		expect(remote.relay.mock.calls).toEqual([
			[
				{
					server: "build box",
					notice: "n.7",
					key: "hmux-session-there",
					text: "Tests pass",
				},
			],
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
		// A command's: no phone takes one yet, so it would only spend budget.
		// Its desktop title names the server.
		const command = await relayedFor(null);
		expect(command.relay).not.toHaveBeenCalled();
		expect(command.notify).toHaveBeenCalledWith(null, "message", "Tests pass", {
			eventId: "notify:n.7",
			server: "build box",
		});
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
			relay: vi.fn(async (): Promise<number | null> => {
				throw "phone_hub_notice_origin_refused";
			}),
		};
		await showBackendNotice(SERVER, notice(from), refused);
		const unmapped = {
			...dependencies(),
			serverName: vi.fn(async (): Promise<string | null> => {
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

describe("installAgentNoticeFeed", () => {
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
		const stop = installAgentNoticeFeed(subscribe, async (profileId, next) => {
			seen.push([profileId, next]);
		});
		await vi.waitFor(() => expect(deliver.size).toBe(2));
		expect([...deliver.keys()].sort()).toEqual(["local", SERVER]);
		deliver.get("local")?.(notice(null));
		deliver.get(SERVER)?.({ kind: "resync" });
		deliver.get(SERVER)?.({ ...notice(null), id: "n.8" });
		expect(seen).toEqual([
			["local", notice(null)],
			[SERVER, { ...notice(null), id: "n.8" }],
		]);
		stop();
	});
});
