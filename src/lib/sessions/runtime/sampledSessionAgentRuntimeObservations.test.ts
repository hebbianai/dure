import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import type { SshState } from "@/types";
import { createSampledSessionAgentRuntimeObservations } from "./sampledSessionAgentRuntimeObservations";
import {
	createSessionRuntimeStoreSlice,
	hasSessionAgentRuntimeObservation,
} from "./sessionRuntimeStoreSlice";

const FRESHNESS_MS = 1_000;

/** The real runtime slice behind a minimal zustand-like host. Every write is
 * checked: a session must never read unobserved between two vouching passes. */
function harness() {
	const observedTrail: Record<string, (boolean | undefined)[]> = {};
	const slice = createSessionRuntimeStoreSlice((updater) => {
		const next = updater(host.state);
		if (next === host.state) {
			host.noops += 1;
			return;
		}
		host.state = { ...host.state, ...next };
		host.writes += 1;
		for (const sessionId of Object.keys(host.state.sessionAgentRuntimeObservers)) {
			observedTrail[sessionId] = [...(observedTrail[sessionId] ?? []), observed(sessionId)];
		}
	});
	const host = {
		noops: 0,
		writes: 0,
		state: { ...slice, sshStates: {}, sshMessages: {} } as ReturnType<
			typeof createSessionRuntimeStoreSlice
		> & {
			sshStates: Record<string, SshState>;
			sshMessages: Record<string, string>;
		},
	};
	const observed = (sessionId: string) =>
		hasSessionAgentRuntimeObservation(
			host.state.sessionAgentRuntimeState[sessionId],
			host.state.sessionAgentRuntimeObservers[sessionId],
		);
	const sampler = createSampledSessionAgentRuntimeObservations({
		begin: (sessionId) => host.state.beginSessionAgentRuntimeObservation(sessionId),
		freshnessMs: FRESHNESS_MS,
	});
	return { host, observed, observedTrail, sampler };
}

const runtimeState = (
	terminalEpoch: string,
	revision: string,
): HmuxAgentRuntimeState =>
	({ terminalEpoch, revision, lifecycle: "running" }) as HmuxAgentRuntimeState;

describe("createSampledSessionAgentRuntimeObservations", () => {
	beforeEach(() => vi.useFakeTimers());
	afterEach(() => vi.useRealTimers());

	it("observes each sampled session and publishes newer states", () => {
		const { host, observed, sampler } = harness();
		sampler.publishPass([{ sessionId: "s1", state: runtimeState("e1", "1") }]);
		expect(observed("s1")).toBe(true);

		sampler.publishPass([{ sessionId: "s1", state: runtimeState("e1", "2") }]);
		expect(host.state.sessionAgentRuntimeState.s1).toEqual(runtimeState("e1", "2"));
		expect(observed("s1")).toBe(true);
	});

	it("writes nothing for a pass that sampled nothing new", () => {
		const { host, sampler } = harness();
		const state = runtimeState("e1", "1");
		sampler.publishPass([{ sessionId: "s1", state }]);
		const writes = host.writes;
		sampler.publishPass([{ sessionId: "s1", state }]);
		expect(host.writes).toBe(writes);
	});

	it("does not take back a newer state another observer published", () => {
		const { host, sampler } = harness();
		sampler.publishPass([{ sessionId: "s1", state: runtimeState("e1", "1") }]);
		const stream = host.state.beginSessionAgentRuntimeObservation("s1");
		stream.publish(runtimeState("e1", "5"));
		sampler.publishPass([{ sessionId: "s1", state: runtimeState("e1", "4") }]);
		expect(host.state.sessionAgentRuntimeState.s1).toEqual(runtimeState("e1", "5"));
	});

	it("releases a session the latest pass did not sample and keeps the rest", () => {
		const { observed, sampler } = harness();
		sampler.publishPass([
			{ sessionId: "s1", state: runtimeState("e1", "1") },
			{ sessionId: "s2", state: runtimeState("e2", "1") },
		]);
		sampler.publishPass([{ sessionId: "s2", state: runtimeState("e2", "1") }]);
		expect(observed("s1")).toBe(false);
		expect(observed("s2")).toBe(true);
	});

	it("lapses when no pass arrives within the freshness window", () => {
		const { observed, sampler } = harness();
		sampler.publishPass([{ sessionId: "s1", state: runtimeState("e1", "1") }]);
		vi.advanceTimersByTime(FRESHNESS_MS - 1);
		sampler.publishPass([{ sessionId: "s1", state: runtimeState("e1", "1") }]);
		vi.advanceTimersByTime(FRESHNESS_MS - 1);
		expect(observed("s1")).toBe(true);
		vi.advanceTimersByTime(1);
		expect(observed("s1")).toBe(false);
	});

	it("follows a new generation without a moment unobserved", () => {
		const { host, observedTrail, sampler } = harness();
		sampler.publishPass([{ sessionId: "s1", state: runtimeState("e1", "9") }]);
		const trailBefore = observedTrail.s1.length;
		sampler.publishPass([{ sessionId: "s1", state: runtimeState("e2", "1") }]);
		expect(observedTrail.s1.slice(trailBefore)).not.toContain(false);
		expect(host.state.sessionAgentRuntimeState.s1).toEqual(runtimeState("e2", "1"));
		expect(Object.values(host.state.sessionAgentRuntimeObservers.s1)).toEqual(["e2"]);
	});

	it("releases everything at once and holds again on the next pass", () => {
		const { observed, sampler } = harness();
		sampler.publishPass([{ sessionId: "s1", state: runtimeState("e1", "1") }]);
		sampler.releaseAll();
		expect(observed("s1")).toBe(false);
		vi.advanceTimersByTime(FRESHNESS_MS);
		sampler.publishPass([{ sessionId: "s1", state: runtimeState("e1", "1") }]);
		expect(observed("s1")).toBe(true);
	});
});
