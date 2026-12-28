import { describe, expect, it, vi } from "vitest";
import type { AgentChangeListener } from "@/lib/agents/agentChangeWatch";
import { installUnlistedManagerListing } from "@/lib/agents/unlistedManagerListing";
import {
	type AgentManagerLinkSyncDependencies,
	holdAgentManagerChoices,
	installAgentFactSync,
	installAgentManagerLinkSync,
} from "@/lib/agents/agentManagerLinkSync";
import {
	type AgentManagerLinkV1,
	withReportedAgentManagerLinks,
} from "@/lib/agents/relations/agentManagerLink";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import type { DureAgentChangeEventV1 } from "@/lib/ipc/dureAgentChanges";
import * as manager from "@/lib/ipc/dureAgentManager";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { testDureBackendProfile } from "@/test/dureBackendRouteFixtures";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

function chatAgent(id: string, backendProfileId: string): Agent {
	return {
		...managedAgentFixture({ id }),
		runtimeBinding: undefined,
		interactionProfile: {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId,
		},
	} as Agent;
}

function capabilityMissing(
	capability = "agent_spawn.parents.v1",
): DureBackendRequestError {
	return new DureBackendRequestError(
		"backend_transport_capability_missing",
		"missing",
		{ kind: "transport" },
		{ capability },
	);
}

const lead = { sessionId: "s-old", workspaceId: "ws", leadAgentId: "lead" };
const MINUTE = 60_000;

function fixture(agents: Agent[]) {
	let current = agents;
	let now = 0;
	const listeners = new Set<() => void>();
	let backstop: (() => void) | undefined;
	let announce: AgentChangeListener = () => undefined;
	const recorded: ReadonlyMap<string, AgentManagerLinkV1>[] = [];
	const read = vi.fn<AgentManagerLinkSyncDependencies["read"]>(
		async (_source, agentIds) => ({
			links: new Map(agentIds.map((agentId) => [agentId, { runParent: lead }])),
			unread: new Set<string>(),
		}),
	);
	const write = (next: readonly Agent[]) => {
		if (next === current) return;
		current = [...next];
		for (const listener of listeners) listener();
	};
	const deps: AgentManagerLinkSyncDependencies = {
		readAgents: () => current,
		subscribe: (listener) => {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		read,
		// As the store does: the answer lands in the Agent list, which
		// notifies its listeners.
		record: (reported) => {
			recorded.push(reported);
			write(withReportedAgentManagerLinks(current, reported));
		},
		names: { ask: () => () => undefined },		watch: (listener) => {
			announce = listener;
			return () => {
				announce = () => undefined;
			};
		},
		now: () => now,
		setInterval: (listener) => {
			backstop = listener;
			return 0 as unknown as ReturnType<typeof setInterval>;
		},
		clearInterval: () => {
			backstop = undefined;
		},
	};
	return {
		deps,
		read,
		recorded,
		setAgents(next: Agent[]) {
			current = next;
			for (const listener of listeners) listener();
		},
		/** The backstop tick, `elapsed` after the previous one. */
		tick: async (elapsed = MINUTE) => {
			now += elapsed;
			backstop?.();
			await settle();
		},
		/** The backend's manager change feed. */
		announce: async (profileId: string, agentIds?: readonly string[]) => {
			announce(profileId, agentIds);
			await settle();
		},
		/** Who was asked about which Agents, `here` being this computer's
		 * backend about a server's. */
		asked: () =>
			read.mock.calls.map(([source, ids]) => [
				source.serverProfileId
					? `here: ${source.serverProfileId}`
					: source.profileId,
				[...ids],
			]),
		agent: (id: string) => current.find((agent) => agent.id === id),
		listening: () => listeners.size,
	};
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

/** What each backend answers, by whom it is asked; a thrown Error is that
 * backend's failure. */
function answers(
	f: ReturnType<typeof fixture>,
	by: Record<string, Record<string, AgentManagerLinkV1> | Error>,
) {
	f.read.mockImplementation(async ({ profileId, serverProfileId }, ids) => {
		const links =
			by[serverProfileId ? `here: ${serverProfileId}` : profileId] ?? {};
		if (links instanceof Error) throw links;
		const said = new Map<string, AgentManagerLinkV1>(Object.entries(links));
		for (const id of ids) {
			said.set(id, { managerChoice: null, ...said.get(id) });
		}
		return { links: said, unread: new Set() };
	});
}

const unreachable = () =>
	new DureBackendRequestError("backend_transport_unreachable", "down", {
		kind: "transport",
	});

describe("an Agent of a server under one of this computer's", () => {
	const started = { runParent: { agentId: "lead-here" } };
	const chosen = { managerChoice: { agentId: "lead-here" } };
	const agents = () => [
		managedAgentFixture({ id: "lead-here" }),
		chatAgent("worker-there", "build-box"),
	];
	const worker = (f: ReturnType<typeof fixture>) => {
		const { runParent, managerChoice } = f.agent("worker-there") ?? {};
		return {
			...(runParent ? { runParent } : {}),
			...(managerChoice ? { managerChoice } : {}),
		};
	};

	it.each([
		["a Run started from here", started],
		["a person's move", chosen],
	])(
		"stays there by this computer's record of %s, also while its server can't be reached",
		async (_label, link) => {
			const f = fixture([...agents(), chatAgent("elsewhere", "gpu-box")]);
			answers(f, {
				"here: build-box": { "worker-there": link },
				"build-box": unreachable(),
			});
			const stop = installAgentManagerLinkSync(f.deps);
			await settle();
			expect(worker(f)).toEqual(link);
			expect(f.asked()).toEqual([
				["local", ["lead-here"]],
				["build-box", ["worker-there"]],
				["here: build-box", ["worker-there"]],
				["gpu-box", ["elsewhere"]],
				["here: gpu-box", ["elsewhere"]],
			]);
			// Only the server is asked again, and its answer changes nothing.
			answers(f, {
				"build-box": { "worker-there": { managerChoice: { topLevel: true } } },
			});
			await f.tick();
			expect(f.asked().slice(5)).toEqual([["build-box", ["worker-there"]]]);
			expect(worker(f)).toEqual({ managerChoice: { topLevel: true }, ...link });
			stop();
		},
	);

	it("gets back a place a later write of the Agent list lost", async () => {
		const f = fixture(agents());
		answers(f, { "here: build-box": { "worker-there": chosen } });
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		f.setAgents(agents());
		await settle();
		expect(worker(f)).toEqual(chosen);
		stop();
	});

	it("is never put there by its server, which means one of its own with that ID", async () => {
		const f = fixture(agents());
		answers(f, {
			"build-box": {
				"worker-there": {
					runParent: { ...lead, leadAgentId: "lead-here" },
					managerChoice: { agentId: "lead-here" },
				},
				// It isn't asked about this one, and answers all the same.
				"lead-here": { managerChoice: { topLevel: true } },
			},
		});
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		expect(worker(f)).toEqual({});
		expect(f.agent("lead-here")).not.toHaveProperty("managerChoice");
		await f.announce("build-box", ["lead-here"]);
		expect(f.asked().filter(([who]) => who === "local")).toHaveLength(1);
		stop();
	});

	it("knows whether its lead is told of it, from its server and from this computer (#4149)", async () => {
		const f = fixture(agents());
		const notTold = () => f.agent("worker-there")?.leadNotTold;
		const reads = async (server: AgentManagerLinkV1, here: AgentManagerLinkV1) => {
			answers(f, {
				"build-box": { "worker-there": server },
				"here: build-box": { "worker-there": here },
			});
			await f.announce("build-box", ["worker-there"]);
			await f.announce("local", ["worker-there"]);
			return notTold();
		};
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		const told = { leadNotTold: false };
		expect(await reads(told, { ...started, ...told })).toBeUndefined();
		// Its Run reports nothing.
		expect(await reads({ leadNotTold: true }, { ...started, ...told })).toBe(true);
		expect(await reads(told, { ...started, ...told })).toBeUndefined();
		// Messages from that server are off here.
		expect(await reads(told, { ...started, leadNotTold: true })).toBe(true);
		expect(await reads(told, { ...started, ...told })).toBeUndefined();
		expect(await reads(told, { ...started, leadNotTold: true })).toBe(true);
		// Asking everything again doesn't clear it meanwhile.
		const records = f.recorded.length;
		await f.announce("local");
		expect(notTold()).toBe(true);
		expect(f.recorded).toHaveLength(records);
		// They were turned off: this computer keeps the Run no more.
		expect(await reads(told, told)).toBe(true);
		expect(worker(f)).toEqual(started);
		stop();
	});

	it("leaves a place this computer's record has no more, also while its server can't be reached", async () => {
		const [here, there] = agents();
		const f = fixture([here, { ...there, ...chosen }]);
		answers(f, {
			"here: build-box": unreachable(),
			"build-box": unreachable(),
		});
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		expect(worker(f)).toEqual(chosen);
		// This computer's record can be read again, and says nothing of it.
		answers(f, { "build-box": unreachable() });
		await f.tick();
		expect(worker(f)).toEqual({});
		stop();
	});

	it("stays where its server has it when its manager is listed by another profile of that server", async () => {
		const f = fixture([
			...agents(),
			chatAgent("lead-there", "build-box-by-address"),
		]);
		const there = { managerChoice: { agentId: "lead-there" } };
		answers(f, { "build-box": { "worker-there": there } });
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		expect(worker(f)).toEqual(there);
		stop();
	});

	it("goes where this computer's backend announces it went, and out again", async () => {
		const f = fixture(agents());
		answers(f, {});
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		const before = f.asked().length;
		answers(f, { "here: build-box": { "worker-there": chosen } });
		await f.announce("local", ["worker-there"]);
		expect(f.asked().slice(before)).toEqual([
			["here: build-box", ["worker-there"]],
		]);
		expect(worker(f)).toEqual(chosen);
		const out = { managerChoice: { runParent: true } } as const;
		answers(f, { "build-box": { "worker-there": out } });
		await f.announce("local", ["worker-there"]);
		await f.announce("build-box", ["worker-there"]);
		expect(worker(f)).toEqual(out);
		stop();
	});

	it("stays nested under an older backend here, which is asked again once it is updated", async () => {
		const [here, there] = agents();
		const f = fixture([here, { ...there, ...started }]);
		answers(f, {
			"here: build-box": capabilityMissing("agent_manager.servers.v1"),
			"build-box": {
				"worker-there": { runParent: { agentId: "remote-lead" } },
			},
		});
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		await f.tick(20 * MINUTE);
		expect(worker(f)).toEqual(started);
		const asksHere = () =>
			f.asked().filter(([who]) => who === "here: build-box").length;
		expect(asksHere()).toBe(1);
		// The updated backend serves in the same app session: its feed opens.
		answers(f, {
			"here: build-box": { "worker-there": { ...started, ...chosen } },
		});
		await f.announce("local");
		expect(asksHere()).toBe(2);
		expect(worker(f)).toEqual({ ...started, ...chosen });
		stop();
	});

	it("follows a move in flight, and what the backends say once it is recorded", async () => {
		const f = fixture(agents());
		const top = { managerChoice: { topLevel: true } } as const;
		const onServer = { "build-box": { "worker-there": top } };
		answers(f, onServer);
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		for (const [link, recorded, then] of [
			[chosen, false, top],
			[chosen, true, chosen],
			[top, false, chosen],
			[top, true, top],
		] as const) {
			const before = f.agent("worker-there")?.managerChoice;
			const release = holdAgentManagerChoices(
				["worker-there"],
				link.managerChoice,
			);
			f.setAgents([...f.deps.readAgents()]);
			await settle();
			expect(worker(f)).toEqual(link);
			if (recorded)
				answers(f, {
					...onServer,
					...(link === chosen && {
						"here: build-box": { "worker-there": chosen },
					}),
				});
			release();
			if (!recorded) {
				f.setAgents(
					f.deps
						.readAgents()
						.map((agent) =>
							agent.id === "worker-there"
								? { ...agent, managerChoice: before }
								: agent,
						),
				);
			}
			await settle();
			expect(worker(f)).toEqual(then);
		}
		stop();
	});
});

it("resets the real manager watch before its first batch, once per opening and again before resync", async () => {
	vi.useFakeTimers();
	const before = useStore.getState();
	useStore.setState({ agents: [chatAgent("lead", "local")] });
	const feeds: ((event: DureAgentChangeEventV1) => void)[] = [];
	const close = vi.fn(async () => {});
	vi.spyOn(manager, "subscribeDureAgentManagerChanges").mockImplementation(async (_, send) => {
		feeds.push(send);
		// The first connection delivers its snapshot before subscribe resolves.
		if (feeds.length === 1) send({ kind: "changed", agentIds: ["early"] });
		return { backend: { id: "here", generation: "one" }, close };
	});
	const read = vi.spyOn(manager, "readAgentManagerLinks").mockImplementation(async (_, ids) => ({
		links: new Map(ids.filter((id) => id !== "lead").map((id) => [id, { runParent: { agentId: "lead" } }])),
		unread: new Set(),
	}));
	let children: string[] = [];
	const stop = installAgentFactSync((named) => { children = [...named.keys()]; });
	try {
		await vi.advanceTimersByTimeAsync(0);
		expect(children).toEqual(["early"]);
		expect(read.mock.calls.map(([, ids]) => ids)).toEqual([["lead"], ["early"]]);
		feeds[0]({ kind: "changed", agentIds: ["next"] });
		await vi.advanceTimersByTimeAsync(0);
		expect(children).toEqual(["early", "next"]);
		feeds[0]({ kind: "resync" });
		feeds[0]({ kind: "changed", agentIds: ["fresh"] });
		await vi.advanceTimersByTimeAsync(0);
		expect(children).toEqual(["fresh"]);
		feeds[0]({ kind: "error", error: capabilityMissing() });
		await vi.advanceTimersByTimeAsync(1_000);
		expect(close).toHaveBeenCalledOnce();
		expect(children).toEqual([]);
		feeds[0]({ kind: "changed", agentIds: ["stale"] });
		feeds[1]({ kind: "changed", agentIds: ["late"] });
		await vi.advanceTimersByTimeAsync(0);
		expect(children).toEqual(["late"]);
		expect(read.mock.calls.map(([, ids]) => ids)).toEqual([
			["lead"], ["early"], ["next"], ["lead"], ["fresh"], ["lead"], ["late"],
		]);
	} finally {
		stop();
		vi.restoreAllMocks();
		useStore.setState(before, true);
		vi.useRealTimers();
	}
});

it("watches mapped configured SSH backends that support manager links before any remote agent is listed (#5008)", async () => {
	const before = useStore.getState();
	const beforeCompat = useBackendCompatibilityStore.getState();
	const buildHost = { id: "host-build", name: "build", host: "build.example.test", port: 22, user: "dure" };
	const lateHost = { id: "host-late", name: "late", host: "late.example.test", port: 22, user: "dure" };
	useStore.setState({ agents: [chatAgent("lead", "local")], sshHosts: [buildHost as never] });
	useBackendCompatibilityStore.setState({
		profiles: [
			testDureBackendProfile("local", "local"),
			testDureBackendProfile("build-box", "ssh", {
				target: { source: "ssh", hostId: "build-box", appHostId: "host-build", remote: { host: "build.example.test", port: 22, user: "dure" } },
			}),
			testDureBackendProfile("gone-box", "ssh", {
				target: { source: "ssh", hostId: "gone-box", appHostId: "host-build", remote: { host: "build.example.test", port: 22, user: "dure" } },
			}),
			testDureBackendProfile("unmapped-box", "ssh", {
				target: { source: "ssh", hostId: "unmapped-box", remote: { host: "unmapped.example.test", port: 22, user: "dure" } },
			}),
			testDureBackendProfile("old-box", "ssh", {
				target: { source: "ssh", hostId: "old-box", appHostId: "host-build", remote: { host: "build.example.test", port: 22, user: "dure" } },
				missingCapabilities: ["agent_manager.v1"],
			}),
		],
		backends: [{ profileId: "gone-box", remote: { host: "build.example.test", port: 22, user: "dure" }, kind: "gone" }],
	});
	const subscribed: string[] = [];
	const feeds = new Map<string, (event: DureAgentChangeEventV1) => void>();
	vi.spyOn(manager, "subscribeDureAgentManagerChanges").mockImplementation(async (profileId, send) => {
		subscribed.push(profileId);
		feeds.set(profileId, send);
		return { backend: { id: profileId, generation: "one" }, close: vi.fn(async () => {}) };
	});
	vi.spyOn(manager, "readAgentManagerLinks").mockImplementation(async (source, ids) => ({
		links: new Map(
			ids
				.filter((id) => source.profileId === "local" && source.serverProfileId === "build-box" && id === "remote-child")
				.map((id) => [id, { runParent: { agentId: "lead" } }]),
		),
		unread: new Set(),
	}));
	let children: ReadonlyMap<string, { profile: string; lead: string }> = new Map();
	const stop = installAgentFactSync((named) => {
		children = named;
	});
	try {
		await settle();
		expect(subscribed.sort()).toEqual(["build-box", "local"]);
		feeds.get("build-box")?.({ kind: "changed", agentIds: ["remote-child"] });
		await settle();
		expect([...children.entries()]).toEqual([["remote-child", { profile: "build-box", lead: "local\nlead" }]]);
		// A profile added after startup (such as dure backend install) is watched once its Host is known.
		useStore.setState({ sshHosts: [buildHost as never, lateHost as never] });
		useBackendCompatibilityStore.setState({
			profiles: [
				...useBackendCompatibilityStore.getState().profiles,
				testDureBackendProfile("late-box", "ssh", {
					target: { source: "ssh", hostId: "late-box", appHostId: "host-late", remote: { host: "late.example.test", port: 22, user: "dure" } },
				}),
			],
		});
		await settle();
		expect(subscribed.sort()).toEqual(["build-box", "late-box", "local"]);
	} finally {
		stop();
		vi.restoreAllMocks();
		useBackendCompatibilityStore.setState(beforeCompat, true);
		useStore.setState(before, true);
	}
});

it("keeps a remote child's link and runtime revival when another SSH profile announces the same child ID (#5008)", async () => {
	const f = fixture([chatAgent("lead", "local")]);
	answers(f, {
		"here: build-b": { "remote-child": { runParent: { agentId: "lead" } } },
	});
	const children = vi.fn();
	let runtime!: (profile: string, ids: readonly string[]) => void;
	const stop = installAgentManagerLinkSync({ ...f.deps, children, followRuntime: (tell) => { runtime = tell; } });
	try {
		await f.announce("build-b", ["remote-child"]);
		expect(children).toHaveBeenLastCalledWith(
			new Map([["remote-child", { profile: "build-b", lead: "local\nlead" }]]),
		);
		// Another profile reaching the same server without a local parent record
		// must not overwrite build-b's pending child.
		await f.announce("build-a", ["remote-child"]);
		expect(children).toHaveBeenLastCalledWith(
			new Map([["remote-child", { profile: "build-b", lead: "local\nlead" }]]),
		);
		// Runtime revival on build-b still refreshes build-b even while build-a also holds the ID.
		f.read.mockClear();
		runtime("build-b", ["remote-child"]);
		await settle();
		expect(f.asked()).toEqual([
			["build-b", ["remote-child"]],
			["here: build-b", ["remote-child"]],
		]);
	} finally {
		stop();
	}
});

describe("installAgentManagerLinkSync", () => {
	it.each(["manager", "runtime"])("lists a revived child on a new %s announcement but skips a replayed snapshot", async (feed) => {
		const f = fixture([chatAgent("lead", "local")]);
		answers(f, { local: { child: { runParent: { agentId: "lead" } } } });
		let runtime!: (profile: string, ids: readonly string[]) => void;
		let stopSync!: () => void;
		let live = false;
		const listed: string[] = [];
		const stop = installUnlistedManagerListing({
			readManagers: () => [], subscribe: () => () => {}, now: Date.now, setTimeout, clearTimeout,
			list: async (id, scope) => {
				listed.push(id);
				if (!live) scope?.child?.absent("ended");
				return live;
			},
		}, (children) => {
			stopSync = installAgentManagerLinkSync({ ...f.deps, children, followRuntime: (tell) => { runtime = tell; } });
		});
		try {
			await f.announce("local", ["child"]);
			await f.announce("local");
			await f.announce("local", ["child"]);
			expect(listed).toEqual(["child"]);
			f.read.mockClear();
			runtime("other", ["child"]);
			await settle();
			expect(f.asked()).toEqual([]);
			live = true;
			if (feed === "manager") await f.announce("local", ["child"]);
			else runtime("local", ["child"]);
			await settle();
			expect(listed).toEqual(["child", "child"]);
		} finally {
			stopSync();
			stop();
		}
	});

	it("rediscovers a child after reconnect only if the runtime is still offered", async () => {
		const f = fixture([chatAgent("lead", "local")]);
		answers(f, { local: { child: { runParent: { agentId: "lead" } } } });
		const children = vi.fn();
		const stop = installAgentManagerLinkSync({ ...f.deps, children });
		await f.announce("local", ["child"]);
		expect(children).toHaveBeenLastCalledWith(new Map([["child", { profile: "local", lead: "local\nlead" }]]));
		f.read.mockClear();
		await f.announce("local");
		expect(f.asked()).toEqual([["local", ["lead"]]]);
		expect(children).toHaveBeenLastCalledWith(new Map());
		stop();
	});

	it("names missing children only under a listed lead, including a server's first child", async () => {
		const f = fixture([chatAgent("lead", "local"), chatAgent("taken", "local")]);
		const started = { runParent: { agentId: "lead" } };
		answers(f, {
			local: { private: started, away: { runParent: { agentId: "someone-else" } } },
			server: { collision: started },
			"here: server": { remote: started, taken: started },
		});
		const children = vi.fn();
		const stop = installAgentManagerLinkSync({ ...f.deps, children });
		await f.announce("local", ["private", "away", "person"]);
		await f.announce("server", ["remote", "collision", "taken"]);
		expect(children).toHaveBeenLastCalledWith(new Map([["private", { profile: "local", lead: "local\nlead" }], ["remote", { profile: "server", lead: "local\nlead" }]]));
		f.setAgents([chatAgent("lead", "local"), chatAgent("private", "local"), chatAgent("taken", "local")]);
		await settle();
		expect(children).toHaveBeenLastCalledWith(new Map([["remote", { profile: "server", lead: "local\nlead" }]]));
		stop();
	});

	it("asks each backend once about the Agents it runs and records the answer", async () => {
		const f = fixture([
			managedAgentFixture({ id: "worker-1" }),
			managedAgentFixture({ id: "worker-2" }),
			chatAgent("chat-worker", "remote-a"),
			{ ...managedAgentFixture({ id: "unbound" }), runtimeBinding: undefined },
		]);
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		expect(f.asked()).toEqual([
			["local", ["worker-1", "worker-2"]],
			["remote-a", ["chat-worker"]],
			["here: remote-a", ["chat-worker"]],
		]);
		expect(f.recorded).toHaveLength(2);
		expect(f.recorded[0]?.get("worker-1")).toEqual({ runParent: lead });

		// A list change asks only about an Agent it has not answered.
		f.setAgents([
			managedAgentFixture({ id: "worker-1" }),
			managedAgentFixture({ id: "worker-2" }),
			managedAgentFixture({ id: "worker-3" }),
		]);
		await settle();
		await f.tick();
		expect(f.asked().slice(3)).toEqual([["local", ["worker-3"]]]);
		stop();
		expect(f.listening()).toBe(0);
	});

	it("records the choice the backend holds over the copy this client kept", async () => {
		const f = fixture([
			{
				...managedAgentFixture({ id: "worker-1" }),
				managerChoice: { topLevel: true },
			},
		]);
		f.read.mockResolvedValueOnce({
			links: new Map([
				["worker-1", { runParent: lead, managerChoice: { agentId: "lead" } }],
			]),
			unread: new Set(),
		});
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		expect(f.agent("worker-1")).toMatchObject({
			runParent: lead,
			managerChoice: { agentId: "lead" },
		});
		stop();
	});

	it("asks again about the Agents a backend announces a new choice for", async () => {
		const f = fixture([
			managedAgentFixture({ id: "worker-1" }),
			managedAgentFixture({ id: "worker-2" }),
			chatAgent("chat-worker", "remote-a"),
		]);
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		f.read.mockResolvedValueOnce({
			links: new Map([
				["worker-2", { managerChoice: { agentId: "worker-1" } }],
			]),
			unread: new Set(),
		});
		await f.announce("local", ["worker-2"]);
		expect(f.asked().slice(3)).toEqual([["local", ["worker-2"]]]);
		expect(f.agent("worker-2")?.managerChoice).toEqual({ agentId: "worker-1" });

		// A resync asks again about every Agent that backend knows of.
		await f.announce("local");
		expect(f.asked().slice(4)).toEqual([
			["local", ["worker-1", "worker-2"]],
			["here: remote-a", ["chat-worker"]],
		]);
		stop();
		await f.announce("local");
		expect(f.read).toHaveBeenCalledTimes(6);
	});

	it("keeps a held move over a read already on its way, and the backend's answer again once refused", async () => {
		const f = fixture([managedAgentFixture({ id: "worker-1" })]);
		f.read.mockImplementation(async (_profile, agentIds) => ({
			links: new Map(
				agentIds.map((agentId) => [
					agentId,
					{ managerChoice: { agentId: "lead" } },
				]),
			),
			unread: new Set(),
		}));
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		expect(f.agent("worker-1")?.managerChoice).toEqual({ agentId: "lead" });

		const release = holdAgentManagerChoices(["worker-1"], {
			topLevel: true,
		});
		f.setAgents(
			f.deps
				.readAgents()
				.map((agent) => ({ ...agent, managerChoice: { topLevel: true } })),
		);
		await f.announce("local", ["worker-1"]);
		expect(f.agent("worker-1")?.managerChoice).toEqual({ topLevel: true });

		release();
		await settle();
		expect(f.agent("worker-1")?.managerChoice).toEqual({ agentId: "lead" });
		stop();
		// A stopped sync holds nothing.
		holdAgentManagerChoices(["worker-1"], { topLevel: true })();
	});

	it("drops an answer from before the change that was announced meanwhile, and asks again", async () => {
		const f = fixture([managedAgentFixture({ id: "worker-1" })]);
		const said = (managerChoice: AgentManagerLinkV1["managerChoice"]) => ({
			links: new Map([["worker-1", { managerChoice }]]),
			unread: new Set<string>(),
		});
		let answer: (read: ReturnType<typeof said>) => void = () => undefined;
		f.read
			.mockReturnValueOnce(
				new Promise((resolve) => {
					answer = resolve;
				}),
			)
			.mockResolvedValueOnce(said({ agentId: "lead" }));
		const stop = installAgentManagerLinkSync(f.deps);
		await f.announce("local", ["worker-1"]);
		answer(said({ topLevel: true }));
		await settle();
		expect(f.recorded.map((links) => links.get("worker-1"))).toEqual([
			{ managerChoice: { agentId: "lead" } },
		]);
		expect(f.read).toHaveBeenCalledTimes(2);
		stop();
	});

	it("retries a failed read on the backstop only, with backoff", async () => {
		const f = fixture([managedAgentFixture({ id: "worker-1" })]);
		f.read
			.mockRejectedValueOnce(new Error("backend restarting"))
			.mockRejectedValueOnce(new Error("still restarting"));
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		// A list change does not ask a failing Agent again.
		f.setAgents([managedAgentFixture({ id: "worker-1", name: "renamed" })]);
		await settle();
		expect(f.read).toHaveBeenCalledTimes(1);
		await f.tick(); // one minute: the first retry is due
		expect(f.read).toHaveBeenCalledTimes(2);
		await f.tick(); // the second retry waits two minutes
		expect(f.read).toHaveBeenCalledTimes(2);
		await f.tick();
		expect(f.read).toHaveBeenCalledTimes(3);
		expect(f.recorded).toHaveLength(1);
		await f.tick(16 * MINUTE);
		expect(f.read).toHaveBeenCalledTimes(3);
		stop();
	});

	it("never asks a backend that predates the read again", async () => {
		const f = fixture([chatAgent("chat-worker", "old-remote")]);
		f.read.mockRejectedValue(capabilityMissing());
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		await f.tick(20 * MINUTE);
		f.setAgents([
			chatAgent("chat-worker", "old-remote"),
			chatAgent("other", "old-remote"),
		]);
		await settle();
		expect(f.asked()).toEqual([
			["old-remote", ["chat-worker"]],
			["here: old-remote", ["chat-worker"]],
		]);
		stop();
	});

	it("asks again for the name of an Agent the backend does not know yet", async () => {
		const f = fixture([chatAgent("new", "local")]);
		const take = vi.fn();
		const says = (names: ReadonlyMap<string, string | null>) =>
			f.read.mockResolvedValue({ links: new Map(), unread: new Set(), names });
		says(new Map());
		const stop = installAgentManagerLinkSync({ ...f.deps, names: { ask: () => take } });
		await settle();
		const known = new Map([["new", null]]);
		says(known);
		await f.tick();
		expect(take.mock.calls.map(([names]) => names)).toEqual([new Map(), known]);
		await f.tick(60 * MINUTE);
		expect(f.read).toHaveBeenCalledTimes(2);
		stop();
	});

	it("asks again about an Agent that left the list and is back", async () => {
		const agent = chatAgent("back", "local");
		const f = fixture([agent]);
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		f.setAgents([]);
		await settle();
		f.setAgents([agent]);
		await settle();
		expect(f.read).toHaveBeenCalledTimes(2);
		stop();
	});

	it("asks every batch even when one fails, and retries only what failed", async () => {
		const agents = Array.from({ length: 130 }, (_, index) =>
			managedAgentFixture({ id: `worker-${index}` }),
		);
		const f = fixture(agents);
		f.read.mockRejectedValueOnce(new Error("busy"));
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		expect(f.asked().map(([, ids]) => ids.length)).toEqual([128, 2]);
		expect(f.recorded).toHaveLength(1);
		await f.tick();
		expect(f.asked().map(([, ids]) => ids.length)).toEqual([128, 2, 128]);
		stop();
	});

	it("retries an Agent whose facts the backend could not read", async () => {
		const f = fixture([
			managedAgentFixture({ id: "worker-1" }),
			managedAgentFixture({ id: "worker-2" }),
		]);
		f.read.mockResolvedValueOnce({
			links: new Map([["worker-1", { runParent: lead }]]),
			unread: new Set(["worker-2"]),
		});
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		expect(f.recorded[0]?.get("worker-1")).toEqual({ runParent: lead });
		await f.tick();
		expect(f.asked()).toEqual([
			["local", ["worker-1", "worker-2"]],
			["local", ["worker-2"]],
		]);
		stop();
	});

	it("records an answer again when a later write of the Agent list drops it", async () => {
		const f = fixture([managedAgentFixture({ id: "worker-1" })]);
		const stop = installAgentManagerLinkSync(f.deps);
		await settle();
		expect(f.agent("worker-1")?.runParent).toEqual(lead);
		// A rehydration from storage written before the answer.
		f.setAgents([managedAgentFixture({ id: "worker-1" })]);
		await settle();
		expect(f.agent("worker-1")?.runParent).toEqual(lead);
		expect(f.read).toHaveBeenCalledTimes(1);
		// An Agent the list still records needs nothing.
		const recorded = f.recorded.length;
		f.setAgents([...f.deps.readAgents()]);
		await settle();
		expect(f.recorded).toHaveLength(recorded);
		stop();
	});

	it("records nothing that arrives after it stopped", async () => {
		const f = fixture([managedAgentFixture({ id: "worker-1" })]);
		let answer: (
			value: Awaited<ReturnType<AgentManagerLinkSyncDependencies["read"]>>,
		) => void = () => undefined;
		f.read.mockImplementationOnce(
			() =>
				new Promise((resolve) => {
					answer = resolve;
				}),
		);
		const stop = installAgentManagerLinkSync(f.deps);
		stop();
		answer({
			links: new Map([["worker-1", { runParent: lead }]]),
			unread: new Set(),
		});
		await settle();
		expect(f.recorded).toEqual([]);
	});
});
