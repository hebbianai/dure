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
	useStore.setState({ agents: initial.agents, sshHosts: initial.sshHosts }),
);

interface TestAgent {
	id: string;
	sessionId: string;
	/** The server's backend profile it runs on; this computer's when absent. */
	server?: string;
}

function asAgents(agents: TestAgent[]): StoreState["agents"] {
	return agents.map(({ server, ...agent }) =>
		server === undefined
			? agent
			: {
					...agent,
					runtimeBinding: {
						runtime: "hmux_managed_v1",
						source: "ssh",
						backendProfileId: server,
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
		relay: vi.fn(async () => {}),
		serverName: vi.fn(async () => serverName),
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

	it("answers a server's notice to that server and hands it to this computer's phones", async () => {
		withAgents([
			{ id: "agent-there", sessionId: "session-there", server: SERVER },
		]);
		const remote = dependencies("build box");
		await showBackendNotice(
			SERVER,
			notice({ agentId: "agent-there", key: "session-there", name: "Builder" }),
			remote,
		);
		expect(remote.notify).toHaveBeenCalledWith(
			"agent-there",
			"message",
			"Tests pass",
			{ eventId: "notify:n.7" },
		);
		expect(remote.answer).toHaveBeenCalledWith(SERVER, {
			notice: "n.7",
			subscriber: SUBSCRIBER,
			status: "shown",
		});
		expect(remote.serverName).toHaveBeenCalledWith(SERVER);
		expect(remote.relay).toHaveBeenCalledWith({
			server: "build box",
			notice: "n.7",
			key: "session-there",
			text: "Tests pass",
		});

		// A command's notice goes without a key, and so does a key the hub
		// does not take.
		const command = dependencies("build box");
		await showBackendNotice(SERVER, notice(null), command);
		const long = dependencies("build box");
		await showBackendNotice(
			SERVER,
			notice({ agentId: "agent-x", key: "k".repeat(65), name: "x" }),
			long,
		);
		for (const sent of [command, long]) {
			expect(sent.relay).toHaveBeenCalledWith({
				server: "build box",
				notice: "n.7",
				text: "Tests pass",
			});
		}
	});

	it("still answers the server when its notice cannot reach the phones", async () => {
		const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
		// A backend on this computer that is not its own has no server name.
		const unnamed = dependencies(null);
		await showBackendNotice("local-dev", notice(null), unnamed);
		expect(unnamed.relay).not.toHaveBeenCalled();
		expect(unnamed.answer).toHaveBeenCalledWith(
			"local-dev",
			expect.objectContaining({ status: "shown" }),
		);

		const refused = {
			...dependencies("build box"),
			relay: vi.fn(async () => {
				throw "phone_hub_notice_origin_refused";
			}),
		};
		await showBackendNotice(SERVER, notice(null), refused);
		const unmapped = {
			...dependencies(),
			serverName: vi.fn(async () => {
				throw new Error("client_backend_host_unmapped");
			}),
		};
		await showBackendNotice(SERVER, notice(null), unmapped);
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
	it("follows this computer's backend and each server this app's agents run on, and shows each notice once", async () => {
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
