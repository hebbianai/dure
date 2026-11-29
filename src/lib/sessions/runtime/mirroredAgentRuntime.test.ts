import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { Agent, AgentActivity, SshState } from "@/types";
import {
	createMirroredAgentRuntimeObservations,
	type MirroredAgentRuntime,
	mirroredAgentRuntime,
	sameMirroredAgentRuntime,
} from "./mirroredAgentRuntime";
import {
	createSessionRuntimeStoreSlice,
	hasSessionAgentRuntimeObservation,
} from "./sessionRuntimeStoreSlice";

const FRESHNESS_MS = 1_000;

/** One window's real runtime slice behind a minimal zustand-like host. */
function windowStore(agents: Agent[] = []) {
	const slice = createSessionRuntimeStoreSlice((updater) => {
		const next = updater(host.state);
		if (next !== host.state) host.state = { ...host.state, ...next };
	});
	const host = {
		state: { ...slice, agents, sshStates: {}, sshMessages: {} } as ReturnType<
			typeof createSessionRuntimeStoreSlice
		> & {
			agents: Agent[];
			sshStates: Record<string, SshState>;
			sshMessages: Record<string, string>;
		},
	};
	const observed = (sessionId: string) =>
		hasSessionAgentRuntimeObservation(
			host.state.sessionAgentRuntimeState[sessionId],
			host.state.sessionAgentRuntimeObservers[sessionId],
		);
	return { host, observed };
}

/** A window that observes nothing itself, holding what the main one sends. */
function followingWindow(agents: Agent[] = []) {
	const window = windowStore(agents);
	const recordExit = vi.fn((agentId: string) =>
		window.host.state.setAgentActivity(agentId, "exited"),
	);
	const mirror = createMirroredAgentRuntimeObservations({
		begin: (sessionId) =>
			window.host.state.beginSessionAgentRuntimeObservation(sessionId),
		recordExit,
		freshnessMs: FRESHNESS_MS,
	});
	// What crosses between windows is JSON.
	const receive = (runtime: MirroredAgentRuntime) =>
		mirror.apply(JSON.parse(JSON.stringify(runtime)));
	return { ...window, mirror, receive, recordExit };
}

const runtimeState = (
	terminalEpoch: string,
	revision: string,
	activity: HmuxAgentRuntimeState["activity"] = "working",
): HmuxAgentRuntimeState => ({
	terminalEpoch,
	revision,
	observedThroughOutputSeq: revision,
	lifecycle: "running",
	activity,
	attention: "none",
	source: "provider_event",
});

const managedAgent = (id: string) =>
	agentFixture({
		id,
		sessionId: `session-${id}`,
		runtimeBinding: managedBindingFixture({ sessionId: `session-${id}` }),
	});

describe("mirroredAgentRuntime", () => {
	it("vouches only for the states a current observation substantiates", () => {
		const main = windowStore();
		main.host.state
			.beginSessionAgentRuntimeObservation("observed")
			.publish(runtimeState("e1", "3"));
		// Converged from an inspection: nothing here observes it.
		main.host.state.setSessionAgentRuntimeState(
			"converged",
			runtimeState("e2", "1"),
		);
		const withdrawn =
			main.host.state.beginSessionAgentRuntimeObservation("withdrawn");
		withdrawn.publish(runtimeState("e3", "1"));
		withdrawn.dispose();

		expect(mirroredAgentRuntime(main.host.state).observed).toEqual([
			{ sessionId: "observed", state: runtimeState("e1", "3") },
		]);
	});

	it("names the recorded exits of Agents bound to a managed Host session", () => {
		const unbound = agentFixture({ id: "unbound" });
		const main = windowStore([
			managedAgent("ended"),
			managedAgent("live"),
			unbound,
		]);
		const activity: Record<string, AgentActivity> = {
			ended: "exited",
			live: "working",
			unbound: "exited",
		};
		for (const [agentId, value] of Object.entries(activity)) {
			main.host.state.setAgentActivity(agentId, value);
		}

		expect(mirroredAgentRuntime(main.host.state).exitedAgentIds).toEqual([
			"ended",
		]);
	});

	it("reads two unchanged readings of a store as the same facts", () => {
		const main = windowStore([managedAgent("ended")]);
		const observation =
			main.host.state.beginSessionAgentRuntimeObservation("s1");
		observation.publish(runtimeState("e1", "1"));
		main.host.state.setAgentActivity("ended", "exited");
		const first = mirroredAgentRuntime(main.host.state);

		expect(
			sameMirroredAgentRuntime(first, mirroredAgentRuntime(main.host.state)),
		).toBe(true);
		observation.publish(runtimeState("e1", "2"));
		expect(
			sameMirroredAgentRuntime(first, mirroredAgentRuntime(main.host.state)),
		).toBe(false);
	});
});

describe("createMirroredAgentRuntimeObservations", () => {
	beforeEach(() => vi.useFakeTimers());
	afterEach(() => vi.useRealTimers());

	it("observes in another window what the main window observes, until it stops", () => {
		const main = windowStore();
		const other = followingWindow();
		const observation =
			main.host.state.beginSessionAgentRuntimeObservation("s1");
		observation.publish(runtimeState("e1", "4"));

		other.receive(mirroredAgentRuntime(main.host.state));
		expect(other.observed("s1")).toBe(true);
		expect(other.host.state.sessionAgentRuntimeState.s1).toEqual(
			runtimeState("e1", "4"),
		);

		observation.publish(runtimeState("e1", "5", "waiting"));
		other.receive(mirroredAgentRuntime(main.host.state));
		expect(other.host.state.sessionAgentRuntimeState.s1?.activity).toBe(
			"waiting",
		);

		// The main window's stream reconnects: it no longer vouches for s1.
		observation.dispose();
		other.receive(mirroredAgentRuntime(main.host.state));
		expect(other.observed("s1")).toBe(false);
	});

	it("lapses once the main window stops repeating what it vouches for", () => {
		const main = windowStore();
		const other = followingWindow();
		main.host.state
			.beginSessionAgentRuntimeObservation("s1")
			.publish(runtimeState("e1", "1"));
		other.receive(mirroredAgentRuntime(main.host.state));

		vi.advanceTimersByTime(FRESHNESS_MS - 1);
		other.receive(mirroredAgentRuntime(main.host.state));
		vi.advanceTimersByTime(FRESHNESS_MS - 1);
		expect(other.observed("s1")).toBe(true);
		vi.advanceTimersByTime(1);
		expect(other.observed("s1")).toBe(false);
	});

	it("keeps a newer state the window observes itself", () => {
		const main = windowStore();
		const other = followingWindow();
		main.host.state
			.beginSessionAgentRuntimeObservation("s1")
			.publish(runtimeState("e1", "2"));
		// A pane in the other window streams the same generation ahead.
		other.host.state
			.beginSessionAgentRuntimeObservation("s1")
			.publish(runtimeState("e1", "3", "waiting"));

		other.receive(mirroredAgentRuntime(main.host.state));
		expect(other.host.state.sessionAgentRuntimeState.s1?.revision).toBe("3");
	});

	it("records each exit once, as it arrives", () => {
		const agents = [managedAgent("ended"), managedAgent("resumed")];
		const main = windowStore(agents);
		const other = followingWindow(agents);
		main.host.state.setAgentActivity("ended", "exited");
		main.host.state.setAgentActivity("resumed", "exited");

		other.receive(mirroredAgentRuntime(main.host.state));
		expect(other.host.state.agentActivity).toEqual({
			ended: "exited",
			resumed: "exited",
		});

		// The other window's own observation moves one on; a repeat of the
		// same exit does not take it back.
		other.host.state.setAgentActivity("resumed", "waiting");
		other.receive(mirroredAgentRuntime(main.host.state));
		expect(other.recordExit).toHaveBeenCalledTimes(2);
		expect(other.host.state.agentActivity.resumed).toBe("waiting");

		// Recorded again only after the main window stopped naming it.
		main.host.state.setAgentActivity("resumed", "working");
		other.receive(mirroredAgentRuntime(main.host.state));
		main.host.state.setAgentActivity("resumed", "exited");
		other.receive(mirroredAgentRuntime(main.host.state));
		expect(other.host.state.agentActivity.resumed).toBe("exited");
	});

	it("releases every held observation and keeps the recorded exits", () => {
		const agents = [managedAgent("ended")];
		const main = windowStore(agents);
		const other = followingWindow(agents);
		main.host.state
			.beginSessionAgentRuntimeObservation("s1")
			.publish(runtimeState("e1", "1"));
		main.host.state.setAgentActivity("ended", "exited");
		other.receive(mirroredAgentRuntime(main.host.state));

		other.mirror.releaseAll();
		expect(other.observed("s1")).toBe(false);
		expect(other.host.state.agentActivity.ended).toBe("exited");
	});
});
