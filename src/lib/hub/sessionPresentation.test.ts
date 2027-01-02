import { expect, it } from "vitest";
import { publishedWait, sessionPresentation } from "./sessionPresentation";

it("keeps unobserved activity absent, sends no Git marks, and carries known location", () => {
	const value = sessionPresentation({
		kind: "agent",
		hostId: "server",
		cwd: "/repo",
		projectId: "project",
		provider: "codex",
	});
	expect(value.activityAt).toBeUndefined();
	// The protocol's `git` field stays for phones that are out; no desktop
	// fills it since the rows lost their marks (#2906).
	expect(value).not.toHaveProperty("git");
	expect(value).toMatchObject({
		hostId: "server",
		cwd: "/repo",
		projectId: "project",
		provider: "codex",
	});
});

it("carries Work's observations only while working, never dating a turn from the row activity", () => {
	const now = { kind: "responding", display: "working", sinceMs: 42, unconfirmed: true, reported: "Reading" } as const;
	const row = sessionPresentation({ displayState: "working", activityAt: 900, now });
	expect(row).toMatchObject({ workingSinceMs: 42, progressUnconfirmed: true, programReport: "Reading" });
	expect(sessionPresentation({ displayState: "working", activityAt: 900 })).not.toHaveProperty("workingSinceMs");
	expect(sessionPresentation({ displayState: "waiting", now })).toEqual(sessionPresentation({ displayState: "waiting" }));
});

it("passes the observed quiet time only for a working turn", () => {
	const now = { kind: "responding", display: "working", quietSinceMs: 42 } as const;
	expect(sessionPresentation({ displayState: "working", now })).toHaveProperty("quietSinceMs", 42);
	expect(sessionPresentation({ displayState: "waiting", now })).not.toHaveProperty("quietSinceMs");
	expect(sessionPresentation({ displayState: "working" })).not.toHaveProperty("quietSinceMs");
});

it("sends both clocks during compaction", () => {
	const now = { kind: "responding", display: "working", sinceMs: 42, compactingSinceMs: 84 } as const;
	expect(sessionPresentation({ displayState: "working", now })).toMatchObject({ workingSinceMs: 42, compactingSinceMs: 84 });
	const idle = sessionPresentation({ displayState: "waiting", now });
	expect(idle).toMatchObject({ displayState: "waiting", compactingSinceMs: 84 });
	expect(idle).not.toHaveProperty("workingSinceMs");
});

it("says where a detail came from, and nothing without one", () => {
	expect(
		sessionPresentation({ detail: "Reviewing the list", detailSource: "activity" }),
	).toMatchObject({ detail: "Reviewing the list", detailSource: "activity" });
	expect(sessionPresentation({ detailSource: "none" })).not.toHaveProperty(
		"detailSource",
	);
});

it("carries a muted agent's mute and nothing for an unmuted one", () => {
	expect(sessionPresentation({ kind: "agent", notificationsMuted: true })).toMatchObject({
		notificationsMuted: true,
	});
	expect(
		JSON.stringify(sessionPresentation({ kind: "agent", notificationsMuted: false })),
	).not.toContain("notificationsMuted");
});

it("names the row's Agent and its manager only when the relation owner knows them", () => {
	expect(
		sessionPresentation({ kind: "agent" }, undefined, {
			agentId: "agent-worker",
			managerAgentId: "agent-lead",
		}),
	).toMatchObject({ agentId: "agent-worker", managerAgentId: "agent-lead" });
	const root = JSON.stringify(
		sessionPresentation({ kind: "agent" }, undefined, { agentId: "agent-lead" }),
	);
	expect(root).toContain('"agentId":"agent-lead"');
	expect(root).not.toContain("managerAgentId");
	expect(JSON.stringify(sessionPresentation({ kind: "term" }))).not.toContain("agentId");
});

it("offers the phone the settings it may change on an Agent row and none on other rows", () => {
	expect(
		sessionPresentation({ kind: "agent" }, undefined, { agentId: "agent-1" })
			.agentSettings,
	).toEqual(["notifications_muted"]);
	expect(sessionPresentation({ kind: "term" })).not.toHaveProperty("agentSettings");
});

it("says that a request is still the lead's only while it is", () => {
	const row = { kind: "agent" as const, displayState: "blocked" as const };
	expect(sessionPresentation({ ...row, waitsForLead: true })).toMatchObject({ displayState: "blocked", waitsForLead: true });
	expect(sessionPresentation({ ...row, waitsForLead: undefined })).not.toHaveProperty("waitsForLead");
});

it("offers the pin only where the Agent's backend listed it, and carries it when on", () => {
	const agent = { agentId: "agent-1" };
	const unpinned = sessionPresentation(
		{ kind: "agent", recoveryPinned: false },
		undefined,
		agent,
	);
	expect(unpinned.agentSettings).toEqual(["recovery_pinned", "notifications_muted"]);
	expect(unpinned).not.toHaveProperty("recoveryPinned");
	expect(
		sessionPresentation({ kind: "agent", recoveryPinned: true }, undefined, agent),
	).toMatchObject({
		recoveryPinned: true,
		agentSettings: ["recovery_pinned", "notifications_muted"],
	});
});

it("names why recovery holds a waiting Agent and the account it waits for", () => {
	expect(
		sessionPresentation({
			kind: "agent",
			continuesAtMs: 1_700_000_600_000,
			heldReason: "other_organization",
			heldAccount: "Work",
		}),
	).toMatchObject({
		continuesAtMs: 1_700_000_600_000,
		heldReason: "other_organization",
		heldAccount: "Work",
	});
	// The account alone says nothing: it names whom a held Agent waits for.
	const plain = JSON.stringify(
		sessionPresentation({
			kind: "agent",
			continuesAtMs: 1_700_000_600_000,
			heldAccount: "Work",
		}),
	);
	expect(plain).not.toContain("heldAccount");
	expect(plain).not.toContain("heldReason");
});

it("carries how far the person read the Agent's turns only while it is known", () => {
	const read = { terminalEpoch: "terminal-1", turns: 4, readThrough: 3 };
	expect(sessionPresentation({ kind: "agent", read })).toMatchObject({ read });
	expect(JSON.stringify(sessionPresentation({ kind: "agent" }))).not.toContain('"read"');
});

it("carries the backend's recovery wait only while one is known", () => {
	expect(
		sessionPresentation({ kind: "agent", displayState: "error", continuesAtMs: 1_700_000_600_000 }),
	).toMatchObject({ displayState: "error", continuesAtMs: 1_700_000_600_000 });
	expect(JSON.stringify(sessionPresentation({ kind: "agent", displayState: "error" }))).not.toContain(
		"continuesAtMs",
	);
});

it("carries a wait after a passing fault with its cause", () => {
	const row = { kind: "agent", displayState: "waiting", continuesAtMs: 1_700_000_600_000 } as const;
	const fault = { agentId: "agent-1", attemptId: "attempt-1" };
	expect(sessionPresentation({ ...row, fault: { ...fault, cause: "overloaded" } })).toMatchObject({
		continuesAtMs: 1_700_000_600_000,
		recoveryFault: { cause: "overloaded" },
	});
	expect(sessionPresentation({ ...row, fault }).recoveryFault).toEqual({});
	expect(sessionPresentation(row)).not.toHaveProperty("recoveryFault");
});

it("says a wait after a passing fault only while the agent shows the error, and no time that has passed", () => {
	const [now, at] = [1_700_000_000_000, 1_700_000_600_000];
	const fault = { agentId: "agent-1", attemptId: "attempt-1" };
	expect(publishedWait(at, fault, true, now)).toEqual({ fault, continuesAtMs: at });
	expect(publishedWait(at, fault, true, at)).toEqual({ fault });
	const unreached = { ...fault, unreached: true } as const;
	expect(publishedWait(at, unreached, true, now)).toEqual({ fault: unreached });
	// It finished a turn since: the wait listed for it is over.
	expect(publishedWait(at, fault, false, now)).toEqual({});
	expect(publishedWait(at, undefined, false, now)).toEqual({ continuesAtMs: at });
});

it("carries a reached usage limit only while one is known", () => {
	expect(
		sessionPresentation({ kind: "agent", displayState: "error", limitResetsAtMs: 1_700_000_900_000 }),
	).toMatchObject({ displayState: "error", limitResetsAtMs: 1_700_000_900_000 });
	expect(JSON.stringify(sessionPresentation({ kind: "agent", displayState: "error" }))).not.toContain(
		"limitResetsAtMs",
	);
});

it("carries the exact settled message time independently of activity and omits unknown results", () => {
	const time = 1_700_000_000_123;
	expect(sessionPresentation({ kind: "agent", activityAt: time + 456, settledAtMs: time }))
		.toMatchObject({ settledAtMs: time, activityAt: time + 456 });
	expect(sessionPresentation({ kind: "agent", activityAt: time })).not.toHaveProperty("settledAtMs");
});

it("publishes Work's structured cause without the provider's words", () => {
	const stop = {
		reason: "provider_error" as const,
		cause: { error: "invalid_request", status: 400, requiredRuntimeVersion: null, words: "private text" },
	};
	const now = { kind: "waits", display: "error", stop } as const;
	expect(sessionPresentation({ displayState: "error", now }).turnFailure).toEqual({
		reason: "provider_error", error: "invalid_request", status: 400,
	});
	expect(sessionPresentation({ displayState: "waiting", now })).not.toHaveProperty("turnFailure");
});

it("carries heavyTurnWait on working or waiting rows and omits it when absent", () => {
	const wait = { program: "cargo", ahead: 1, sinceMs: 1_700_000_000_000 } as const;
	const now = { kind: "responding", display: "working", sinceMs: 42, heavyTurnWait: wait } as const;
	expect(sessionPresentation({ displayState: "working", now })).toMatchObject({
		workingSinceMs: 42,
		heavyTurnWait: wait,
	});
	expect(sessionPresentation({ displayState: "waiting", now })).toMatchObject({
		displayState: "waiting",
		heavyTurnWait: wait,
	});
	expect(sessionPresentation({ displayState: "working" })).not.toHaveProperty("heavyTurnWait");
});

it("keeps the terminal fallback for phones without the resume choice", () => {
	expect(sessionPresentation({ hostWait: { reason: "resume_choice", attentionId: "a1" } }))
		.toMatchObject({ terminalDialog: true, resumeChoice: "a1" });
});
