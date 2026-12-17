import { expect, it } from "vitest";
import { sessionPresentation } from "./sessionPresentation";

it("keeps unobserved activity and Git absent while carrying known location", () => {
	const value = sessionPresentation({
		kind: "agent",
		hostId: "server",
		cwd: "/repo",
		projectId: "project",
		provider: "codex",
	});
	expect(value.activityAt).toBeUndefined();
	expect(value.git).toBeUndefined();
	expect(value).toMatchObject({
		hostId: "server",
		cwd: "/repo",
		projectId: "project",
		provider: "codex",
	});
});

it("carries desktop patch file counts independently of line counts", () => {
	const badge = {
		ahead: 1,
		behind: 6,
		committed: { files: 2, added: 300 },
		worktree: { files: 51, added: 1800 },
	};
	expect(
		sessionPresentation(
			{ activityAt: 1_700_000_000_000, detail: "Reviewing the list" },
			badge,
		),
	).toMatchObject({
		activityAt: 1_700_000_000_000,
		detail: "Reviewing the list",
		git: { committed: 2, worktree: 51, ahead: 1, behind: 6 },
	});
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
		sessionPresentation({ kind: "agent" }, undefined, undefined, {
			agentId: "agent-worker",
			managerAgentId: "agent-lead",
		}),
	).toMatchObject({ agentId: "agent-worker", managerAgentId: "agent-lead" });
	const root = JSON.stringify(
		sessionPresentation({ kind: "agent" }, undefined, undefined, { agentId: "agent-lead" }),
	);
	expect(root).toContain('"agentId":"agent-lead"');
	expect(root).not.toContain("managerAgentId");
	expect(JSON.stringify(sessionPresentation({ kind: "term" }))).not.toContain("agentId");
});

it("offers the phone the settings it may change on an Agent row and none on other rows", () => {
	expect(
		sessionPresentation({ kind: "agent" }, undefined, undefined, { agentId: "agent-1" })
			.agentSettings,
	).toEqual(["notifications_muted"]);
	expect(sessionPresentation({ kind: "term" })).not.toHaveProperty("agentSettings");
});

it("offers the pin only where the Agent's backend listed it, and carries it when on", () => {
	const agent = { agentId: "agent-1" };
	const unpinned = sessionPresentation(
		{ kind: "agent", recoveryPinned: false },
		undefined,
		undefined,
		agent,
	);
	expect(unpinned.agentSettings).toEqual(["recovery_pinned", "notifications_muted"]);
	expect(unpinned).not.toHaveProperty("recoveryPinned");
	expect(
		sessionPresentation({ kind: "agent", recoveryPinned: true }, undefined, undefined, agent),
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
