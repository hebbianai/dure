import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentChangeListener } from "@/lib/agents/agentChangeWatch";
import {
	type AgentMuteBackends,
	installAgentMuteSync,
	MUTE_RETRY_MS,
} from "@/lib/agents/agentMuteSync";
import {
	agentMute,
	setAgentNotificationsMuted,
} from "@/lib/agents/agentNotificationMute";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";

type StoreState = ReturnType<typeof useStore.getState>;
const initialAgents = useStore.getState().agents;
const SERVER = "ssh-build";

const olderBackend = new DureBackendRequestError(
	"backend_transport_capability_missing",
	"missing",
	{ kind: "operation", disposition: "retry_same" },
	{ capability: "agent_mute.v1" },
);
const unknownAgent = new DureBackendRequestError(
	"agent_mute_agent_not_found",
	"unknown",
	{ kind: "operation", disposition: "terminal" },
);

/** A backend that holds mutes as the real one does (`agent_mutes.rs`). */
class Backend {
	held = new Map<string, boolean>();
	failure: unknown;
	calls: string[] = [];
	/** Set, an answer leaves the backend only once this resolves. */
	slow: Promise<void> | undefined;
	private listeners = new Set<AgentChangeListener>();

	client: AgentMuteBackends = {
		read: async (_profile, ids) =>
			this.answer(
				`read ${ids.length}`,
				() => new Map([...this.held].filter(([id]) => ids.includes(id))),
			),
		set: async (_profile, { agentId, muted }, { initial = false } = {}) =>
			this.answer(`${initial ? "initial" : "change"} ${muted}`, () => {
				if (!initial || !this.held.has(agentId)) this.set(agentId, muted);
				return this.held.get(agentId) ?? false;
			}),
		watch: (listener) => {
			this.listeners.add(listener);
			return () => this.listeners.delete(listener);
		},
	};

	private async answer<T>(call: string, work: () => T): Promise<T> {
		this.calls.push(call);
		if (this.failure) throw this.failure;
		const answer = work();
		await this.slow;
		return answer;
	}

	/** Another computer or a phone sets it. */
	set(agentId: string, muted: boolean) {
		const changed = (this.held.get(agentId) ?? false) !== muted;
		this.held.set(agentId, muted);
		if (changed) this.announce([agentId]);
	}

	/** The backend's feed; no Agents: it opened. */
	announce(agentIds?: readonly string[]) {
		for (const listener of this.listeners) listener(SERVER, agentIds);
	}
}

const agent = (id: string, rest: object = {}) => ({
	id,
	sessionId: `s.${id}`,
	runtimeBinding: {
		runtime: "hmux_managed_v1",
		source: "ssh",
		backendProfileId: SERVER,
	},
	...rest,
});
const withAgents = (...agents: object[]) =>
	useStore.setState({ agents: agents as unknown as StoreState["agents"] });
const mute = (id = "agent-1") => {
	const found = useStore.getState().agents.find((agent) => agent.id === id);
	return found && agentMute(found);
};
const settled = () => vi.advanceTimersByTimeAsync(0);
/** A promise and what resolves it. */
function held() {
	let release = () => {};
	const until = new Promise<void>((resolve) => {
		release = resolve;
	});
	return { until, release };
}

let backend: Backend;
let stop: () => void;
const start = async () => {
	stop = installAgentMuteSync(backend.client);
	await settled();
};

beforeEach(() => {
	vi.useFakeTimers();
	backend = new Backend();
	stop = () => {};
});
afterEach(() => {
	stop();
	vi.useRealTimers();
	useStore.setState({ agents: initialAgents });
});

describe("the person's mutes and the backend that holds them", () => {
	it("sends a change, and shows what the backend holds", async () => {
		withAgents(agent("agent-1"));
		await start();
		setAgentNotificationsMuted("agent-1", true);
		expect(mute()).toEqual({ muted: true, held: false });
		await settled();
		expect(backend.held.get("agent-1")).toBe(true);
		expect(mute()).toEqual({ muted: true, held: true });

		setAgentNotificationsMuted("agent-1", false);
		await settled();
		expect(backend.held.get("agent-1")).toBe(false);
		expect(mute()).toEqual({ muted: false, held: false });
		expect(backend.calls).not.toContain("initial true");
	});

	it("follows a change made on a phone or another computer", async () => {
		backend.set("agent-1", true);
		withAgents(agent("agent-1"));
		await start();
		expect(mute()).toEqual({ muted: true, held: true });
		backend.set("agent-1", false);
		await settled();
		expect(mute()).toEqual({ muted: false, held: false });
	});

	it("keeps a change made while the backend is away, also over a restart", async () => {
		backend.set("agent-1", true);
		withAgents(agent("agent-1", { notificationsMuted: true, muteHeld: true }));
		backend.failure = "backend_transport_timeout";
		await start();
		setAgentNotificationsMuted("agent-1", false);
		await settled();
		expect(mute()).toEqual({ muted: false, held: true });
		stop();
		backend.failure = undefined;
		await start();
		expect(backend.held.get("agent-1")).toBe(false);
		expect(mute()).toEqual({ muted: false, held: false });
	});

	it("asks a backend that is away again after a while, however much else happens", async () => {
		backend.held.set("agent-2", true);
		withAgents(agent("agent-1"), agent("agent-2"));
		backend.failure = "backend_transport_timeout";
		await start();
		for (let turn = 0; turn < 20; turn += 1) {
			withAgents(
				agent("agent-1"),
				agent("agent-2"),
				agent(`agent-more-${turn}`),
			);
			await settled();
		}
		expect(backend.calls).toEqual(["read 2"]);
		setAgentNotificationsMuted("agent-1", true);
		backend.failure = undefined;
		await vi.advanceTimersByTimeAsync(MUTE_RETRY_MS);
		expect(backend.held.get("agent-1")).toBe(true);
		expect(mute("agent-2")).toEqual({ muted: true, held: true });
	});

	it("sends at once when a backend that was away opens its feed", async () => {
		withAgents(agent("agent-1"));
		backend.failure = "backend_transport_timeout";
		await start();
		setAgentNotificationsMuted("agent-1", true);
		backend.failure = undefined;
		backend.announce();
		await settled();
		expect(backend.held.get("agent-1")).toBe(true);
	});

	it.each([
		{ clicks: [true, false] },
		{ clicks: [true, false, true, false] },
		{ clicks: [true, false, true] },
	])("ends with the last of $clicks made in quick turn", async ({ clicks }) => {
		withAgents(agent("agent-1"));
		await start();
		for (const muted of clicks) setAgentNotificationsMuted("agent-1", muted);
		await settled();
		const last = clicks[clicks.length - 1];
		expect(backend.held.get("agent-1")).toBe(last);
		expect(mute()).toEqual({ muted: last, held: last });
	});

	it("keeps what the person does while a question is on its way", async () => {
		backend.set("agent-1", true);
		withAgents(agent("agent-1", { notificationsMuted: true, muteHeld: true }));
		const { until, release } = held();
		backend.slow = until;
		await start();
		// The answer, muted, has left the backend and arrives after this.
		setAgentNotificationsMuted("agent-1", false);
		release();
		await settled();
		expect(mute()).toEqual({ muted: false, held: false });
		expect(backend.held.get("agent-1")).toBe(false);
	});

	it("takes no word on an Agent from a read that a change overtook", async () => {
		withAgents(agent("agent-1", { muteHeld: false }), agent("agent-2"));
		const { until, release } = held();
		const { read, set } = backend.client;
		// The read reaches the backend after the change that went out later, and
		// its answer is here first.
		backend.client.read = async (...question) => {
			await Promise.resolve();
			return read(...question);
		};
		backend.client.set = async (...question) => {
			const answer = await set(...question);
			await until;
			return answer;
		};
		stop = installAgentMuteSync(backend.client);
		setAgentNotificationsMuted("agent-1", true);
		setAgentNotificationsMuted("agent-1", false);
		await settled();
		release();
		await settled();
		expect(backend.held.get("agent-1")).toBe(false);
		expect(mute()).toEqual({ muted: false, held: false });
	});

	it("reads again what changed while it was being read", async () => {
		withAgents(agent("agent-1"));
		const { until, release } = held();
		backend.slow = until;
		await start();
		backend.set("agent-1", true);
		release();
		await settled();
		expect(mute()).toEqual({ muted: true, held: true });
	});

	it("reads many Agents in batches, each recorded at once", async () => {
		const many = Array.from({ length: 300 }, (_, index) => `agent-${index}`);
		for (const id of many) backend.held.set(id, true);
		withAgents(...many.map((id) => agent(id)));
		let writes = 0;
		const unsubscribe = useStore.subscribe(() => {
			writes += 1;
		});
		await start();
		unsubscribe();
		expect(backend.calls).toEqual(["read 128", "read 128", "read 44"]);
		expect(writes).toBe(3);
		expect(many.every((id) => mute(id)?.muted)).toBe(true);
	});
});

describe("a mute this app kept from before", () => {
	const kept = agent("agent-1", { notificationsMuted: true });

	it("goes to the backend once", async () => {
		withAgents(kept, agent("agent-2"));
		await start();
		expect(backend.held).toEqual(new Map([["agent-1", true]]));
		expect(
			backend.calls.filter((call) => call === "initial true"),
		).toHaveLength(1);
		expect(mute()).toEqual({ muted: true, held: true });
		// One nobody ever muted is nothing to send.
		expect(mute("agent-2")).toEqual({ muted: false, held: undefined });
	});

	it("gives way to what somebody has set there since", async () => {
		backend.set("agent-1", false);
		withAgents(kept);
		await start();
		expect(backend.held.get("agent-1")).toBe(false);
		expect(mute()).toEqual({ muted: false, held: false });
	});

	it("is the person's own once they choose it again", async () => {
		backend.set("agent-1", false);
		withAgents(kept);
		const { until, release } = held();
		backend.slow = until;
		await start();
		setAgentNotificationsMuted("agent-1", false);
		setAgentNotificationsMuted("agent-1", true);
		release();
		await settled();
		expect(backend.held.get("agent-1")).toBe(true);
		expect(mute()).toEqual({ muted: true, held: true });
	});

	it("goes again to a backend that lost what it held", async () => {
		withAgents(agent("agent-1", { notificationsMuted: true, muteHeld: true }));
		await start();
		await vi.advanceTimersByTimeAsync(10 * MUTE_RETRY_MS);
		// The last one follows the backend's own word of the change.
		expect(backend.calls).toEqual(["read 1", "initial true", "read 1"]);
		expect(mute()).toEqual({ muted: true, held: true });
	});

	it.each([
		["the backend predates mutes", olderBackend],
		["the backend does not know the agent", unknownAgent],
	])("stays this app's, asked once, where %s", async (_label, failure) => {
		backend.failure = failure;
		withAgents(kept);
		await start();
		await vi.advanceTimersByTimeAsync(10 * MUTE_RETRY_MS);
		expect(backend.calls).toEqual(["initial true"]);
		expect(mute()).toEqual({ muted: true, held: undefined });

		// It was updated, or it knows the agent now: its feed opens.
		backend.failure = undefined;
		backend.announce();
		await settled();
		expect(backend.held.get("agent-1")).toBe(true);
	});
});
