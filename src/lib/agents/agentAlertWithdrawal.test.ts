import { describe, expect, it, vi } from "vitest";
import {
	type AgentAlertWithdrawalPorts,
	createAgentAlertWithdrawal,
	type DirectReadSnapshot,
	isAnswerAlertSettled,
	isKeptAlertSettled,
	isSummaryAlertSettled,
	isWaitAlertSettled,
	type WaitSettlementSnapshot,
} from "@/lib/agents/agentAlertWithdrawal";
import type { AgentReadMarks } from "@/lib/agents/agentReadMarks";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";

const LOCAL = new Set([LOCAL_BACKEND_PROFILE]);

describe("isWaitAlertSettled", () => {
	const wait = (
		kind: "approval" | "input" | "signIn" | "failure" | "exited",
		eventId = "hmux:s:e1:attention:a1",
	) => ({ kind: "wait" as const, eventId, agentId: "agent-a", wait: kind });

	it("keeps alerts when state is unknown or absent", () => {
		for (const state of [undefined, "unknown"] as const) {
			const snap: WaitSettlementSnapshot = { displayStates: { "agent-a": state } };
			expect(isWaitAlertSettled(wait("approval"), snap)).toBe(false);
			expect(isWaitAlertSettled(wait("input"), snap)).toBe(false);
			expect(isWaitAlertSettled(wait("signIn"), snap)).toBe(false);
			expect(isWaitAlertSettled(wait("failure"), snap)).toBe(false);
			expect(isWaitAlertSettled(wait("exited"), snap)).toBe(false);
		}
	});

	it("keeps each wait while its own state stands, and settles it once left", () => {
		expect(isWaitAlertSettled(wait("approval"), { displayStates: { "agent-a": "blocked" } })).toBe(false);
		expect(isWaitAlertSettled(wait("approval"), { displayStates: { "agent-a": "working" } })).toBe(true);
		expect(isWaitAlertSettled(wait("approval"), { displayStates: { "agent-a": "waiting" } })).toBe(true);
		expect(isWaitAlertSettled(wait("approval"), { displayStates: { "agent-a": "exited" } })).toBe(true);

		expect(isWaitAlertSettled(wait("input"), { displayStates: { "agent-a": "input" } })).toBe(false);
		expect(isWaitAlertSettled(wait("input"), { displayStates: { "agent-a": "working" } })).toBe(true);

		expect(isWaitAlertSettled(wait("signIn"), { displayStates: { "agent-a": "signedOut" } })).toBe(false);
		expect(isWaitAlertSettled(wait("signIn"), { displayStates: { "agent-a": "connecting" } })).toBe(true);
		expect(isWaitAlertSettled(wait("signIn"), { displayStates: { "agent-a": "waiting" } })).toBe(true);

		expect(isWaitAlertSettled(wait("failure"), { displayStates: { "agent-a": "error" } })).toBe(false);
		expect(isWaitAlertSettled(wait("failure"), { displayStates: { "agent-a": "limit" } })).toBe(false);
		// A failed agent put to rest flashes "exited" before async recovery facts land.
		expect(isWaitAlertSettled(wait("failure"), { displayStates: { "agent-a": "exited" } })).toBe(false);
		expect(isWaitAlertSettled(wait("failure"), { displayStates: { "agent-a": "connecting" } })).toBe(true);
		expect(isWaitAlertSettled(wait("failure"), { displayStates: { "agent-a": "working" } })).toBe(true);
		expect(isWaitAlertSettled(wait("failure"), { displayStates: { "agent-a": "waiting" } })).toBe(true);

		expect(isWaitAlertSettled(wait("exited", "exited:agent-a:e1"), { displayStates: { "agent-a": "exited" } })).toBe(false);
		expect(isWaitAlertSettled(wait("exited", "exited:agent-a:e1"), { displayStates: { "agent-a": "waiting" } })).toBe(true);
		expect(isWaitAlertSettled(wait("exited", "exited:agent-a:e1"), { displayStates: { "agent-a": "connecting" } })).toBe(true);
	});

	it("settles an older wait when a newer non-completion episode replaces it, but never on done or exited", () => {
		const alert = wait("approval", "hmux:s:e1:attention:a1");
		// Replaced by a newer approval episode while staying blocked.
		expect(
			isWaitAlertSettled(alert, {
				displayStates: { "agent-a": "blocked" },
				episodeIds: { "agent-a": "hmux:s:e1:attention:a2" },
				episodeKinds: { "agent-a": "approval" },
			}),
		).toBe(true);
		// A background turn completion bump does not settle an active approval.
		expect(
			isWaitAlertSettled(alert, {
				displayStates: { "agent-a": "blocked" },
				episodeIds: { "agent-a": "hmux:s:e1:turn:2" },
				episodeKinds: { "agent-a": "done" },
			}),
		).toBe(false);
		// An earlier episode id never settles an exited alert while still exited.
		expect(
			isWaitAlertSettled(wait("exited", "exited:agent-a:e1"), {
				displayStates: { "agent-a": "exited" },
				episodeIds: { "agent-a": "hmux:s:e1:attention:a1" },
				episodeKinds: { "agent-a": "approval" },
			}),
		).toBe(false);
	});
});

describe("isAnswerAlertSettled", () => {
	const answer = (turns: number, terminalEpoch = "epoch-1") => ({
		kind: "answer" as const,
		eventId: `notify:t.${turns}`,
		agentId: "agent-a",
		terminalEpoch,
		turns,
	});

	it("judges each answer by its own epoch and turn count and ignores prototype properties", () => {
		expect(isAnswerAlertSettled(answer(1), {})).toBe(false);
		expect(isAnswerAlertSettled(answer(1), { "agent-a": { "epoch-2": 5 } })).toBe(false);
		expect(isAnswerAlertSettled(answer(2), { "agent-a": { "epoch-1": 1 } })).toBe(false);
		expect(isAnswerAlertSettled(answer(1), { "agent-a": { "epoch-1": 1 } })).toBe(true);
		expect(isAnswerAlertSettled(answer(1), { "agent-a": { "epoch-1": 2 } })).toBe(true);
		expect(isAnswerAlertSettled(answer(1, "toString"), { "agent-a": {} })).toBe(false);
		// Reading turn 1 settles turn 1 while keeping newer unread turn 2.
		const marks = { "agent-a": { "epoch-1": 1 } };
		expect(isAnswerAlertSettled(answer(1), marks)).toBe(true);
		expect(isAnswerAlertSettled(answer(2), marks)).toBe(false);
	});
});

describe("isKeptAlertSettled and isSummaryAlertSettled", () => {
	const kept = (
		seq: number,
		organization = "org-local",
		conversation = "cnv-1",
		profiles: ReadonlySet<string> = LOCAL,
	) => ({
		kind: "kept" as const,
		eventId: `notify:${conversation}:${seq}`,
		profiles,
		organization,
		conversation,
		seq,
	});

	it("settles a kept message only when loaded, read through its seq, on the same server, with no open question", () => {
		const unread: DirectReadSnapshot = {
			rows: [{ profile: LOCAL_BACKEND_PROFILE, organization: "org-local", conversation: "cnv-1", newestSeq: 2, lastReadSeq: 1, unread: 1, asking: 0 }],
			completeProfiles: LOCAL,
		};
		expect(isKeptAlertSettled(kept(1), unread)).toBe(true);
		expect(isKeptAlertSettled(kept(2), unread)).toBe(false);

		// heardReadMark ahead of newestSeq must not settle before message seq (and its asking count) loads.
		const heardAhead: DirectReadSnapshot = {
			rows: [{ profile: LOCAL_BACKEND_PROFILE, organization: "org-local", conversation: "cnv-1", newestSeq: 1, lastReadSeq: 2, unread: 0, asking: 0 }],
			completeProfiles: LOCAL,
		};
		expect(isKeptAlertSettled(kept(2), heardAhead)).toBe(false);

		// Open question stays even after the conversation was read.
		const asking: DirectReadSnapshot = {
			rows: [{ profile: LOCAL_BACKEND_PROFILE, organization: "org-local", conversation: "cnv-1", newestSeq: 2, lastReadSeq: 2, unread: 0, asking: 1 }],
			completeProfiles: LOCAL,
		};
		expect(isKeptAlertSettled(kept(2), asking)).toBe(false);

		// Matching org/conversation on a DIFFERENT server never settles this server's alert.
		expect(isKeptAlertSettled(kept(1, "org-local", "cnv-1", new Set(["ssh-other"])), unread)).toBe(false);
		// Aliased SSH profiles for the same server match the canonical direct profile.
		const remote: DirectReadSnapshot = {
			rows: [{ profile: "ssh-build", organization: "org-build", conversation: "cnv-1", newestSeq: 1, lastReadSeq: 1, unread: 0, asking: 0 }],
			completeProfiles: new Set(["ssh-build"]),
		};
		expect(
			isKeptAlertSettled(
				kept(1, "org-build", "cnv-1", new Set(["ssh-build", "ssh-build-alias"])),
				remote,
			),
		).toBe(true);
	});

	it("settles a multi-message summary only when its server has a complete list and all its rows are read and answered", () => {
		const summary = {
			kind: "summary" as const,
			eventId: "notify:cnv-1:3",
			profiles: new Set(["ssh-build", "ssh-build-alias"]),
			organization: "org-build",
			conversation: "cnv-1",
			seq: 3,
		};
		const base: DirectReadSnapshot = {
			rows: [
				{ profile: "ssh-build", organization: "org-build", conversation: "cnv-1", newestSeq: 3, lastReadSeq: 3, unread: 0, asking: 0 },
				{ profile: "ssh-build", organization: "org-build", conversation: "cnv-2", newestSeq: 4, lastReadSeq: 4, unread: 0, asking: 0 },
				// Unread on another server does not block this server's summary.
				{ profile: LOCAL_BACKEND_PROFILE, organization: "org-local", conversation: "cnv-9", newestSeq: 5, lastReadSeq: 0, unread: 5, asking: 1 },
			],
			completeProfiles: new Set(["ssh-build"]),
		};
		expect(isSummaryAlertSettled(summary, base)).toBe(true);
		// Incomplete / paginated or not-ready profile keeps the summary alert.
		expect(isSummaryAlertSettled(summary, { ...base, completeProfiles: new Set([LOCAL_BACKEND_PROFILE]) })).toBe(false);
		// Another server with same org/conversation cannot satisfy the anchor.
		expect(
			isSummaryAlertSettled(summary, {
				...base,
				rows: [
					{ profile: "ssh-other", organization: "org-build", conversation: "cnv-1", newestSeq: 3, lastReadSeq: 3, unread: 0, asking: 0 },
				],
			}),
		).toBe(false);
		// Unread conversation on the same server keeps the summary alert.
		expect(
			isSummaryAlertSettled(summary, {
				...base,
				rows: [base.rows[0], { ...base.rows[1], unread: 1 }],
			}),
		).toBe(false);
	});
});

describe("createAgentAlertWithdrawal", () => {
	function harness(maxTracked?: number) {
		let wait: WaitSettlementSnapshot = { displayStates: {} };
		let marks: Record<string, AgentReadMarks> = {};
		let direct: DirectReadSnapshot = { rows: [], completeProfiles: new Set() };
		let onAttention: (() => void) | undefined;
		let onDirect: (() => void) | undefined;
		const withdraw = vi.fn();
		const directWatchStarts = vi.fn();
		const directWatchStops = vi.fn();
		const ports: AgentAlertWithdrawalPorts = {
			readWait: () => wait,
			readMarks: () => marks,
			readDirect: () => direct,
			subscribeAttention: (listener) => {
				onAttention = listener;
				return () => {
					onAttention = undefined;
				};
			},
			watchDirect: (listener) => {
				directWatchStarts();
				onDirect = listener;
				return () => {
					directWatchStops();
					onDirect = undefined;
				};
			},
			withdraw,
			...(maxTracked === undefined ? {} : { maxTracked }),
		};
		const controller = createAgentAlertWithdrawal(ports);
		controller.start();
		return {
			controller,
			withdraw,
			directWatchStarts,
			directWatchStops,
			setWait(next: WaitSettlementSnapshot) {
				wait = next;
				onAttention?.();
			},
			setMarks(next: Record<string, AgentReadMarks>) {
				marks = next;
				onAttention?.();
			},
			setDirect(next: DirectReadSnapshot) {
				direct = next;
				onDirect?.();
			},
		};
	}

	it("withdraws a wait alert once settled and holds no direct watch for it", () => {
		const h = harness();
		h.setWait({ displayStates: { "agent-a": "blocked" } });
		const tracked = h.controller.begin({
			kind: "wait",
			eventId: "hmux:s:e1:attention:a1",
			agentId: "agent-a",
			wait: "approval",
		});
		tracked.finish(true);
		expect(h.directWatchStarts).not.toHaveBeenCalled();
		expect(h.withdraw).not.toHaveBeenCalled();

		// Unreachable/unknown never withdraws.
		h.setWait({ displayStates: { "agent-a": "unknown" } });
		expect(h.withdraw).not.toHaveBeenCalled();

		// Approved on phone -> working -> withdrawn once.
		h.setWait({ displayStates: { "agent-a": "working" } });
		expect(h.withdraw).toHaveBeenCalledTimes(1);
		expect(h.withdraw).toHaveBeenCalledWith(["hmux:s:e1:attention:a1"]);
		expect(h.controller.size()).toBe(0);
	});

	it("withdraws immediately if an alert settles while its systemNotify IPC is still in flight", () => {
		const h = harness();
		h.setWait({ displayStates: { "agent-a": "blocked" } });
		const tracked = h.controller.begin({
			kind: "wait",
			eventId: "hmux:s:e1:attention:a1",
			agentId: "agent-a",
			wait: "approval",
		});
		// Approved before systemNotify resolves.
		h.setWait({ displayStates: { "agent-a": "working" } });
		expect(h.withdraw).toHaveBeenCalledWith(["hmux:s:e1:attention:a1"]);
		// Resolving afterward does not withdraw a second time or re-track.
		tracked.finish(true);
		expect(h.withdraw).toHaveBeenCalledTimes(1);
		expect(h.controller.size()).toBe(0);
	});

	it("drops an alert and releases the direct watch if dispatch did not show it", () => {
		const h = harness();
		const tracked = h.controller.begin({
			kind: "kept",
			eventId: "notify:cnv-1:1",
			profiles: LOCAL,
			organization: "org-local",
			conversation: "cnv-1",
			seq: 1,
		});
		expect(h.directWatchStarts).toHaveBeenCalledTimes(1);
		tracked.finish(false);
		expect(h.controller.size()).toBe(0);
		expect(h.directWatchStops).toHaveBeenCalledTimes(1);
		expect(h.withdraw).not.toHaveBeenCalled();
	});

	it("holds a background direct watch only while kept alerts remain, and withdraws only read ones", () => {
		const h = harness();
		h.setDirect({
			rows: [
				{ profile: LOCAL_BACKEND_PROFILE, organization: "org-local", conversation: "cnv-1", newestSeq: 2, lastReadSeq: 0, unread: 2, asking: 0 },
				{ profile: "ssh-build", organization: "org-build", conversation: "cnv-2", newestSeq: 1, lastReadSeq: 0, unread: 1, asking: 0 },
			],
			completeProfiles: new Set([LOCAL_BACKEND_PROFILE, "ssh-build"]),
		});
		h.controller.begin({
			kind: "kept",
			eventId: "notify:cnv-1:1",
			profiles: LOCAL,
			organization: "org-local",
			conversation: "cnv-1",
			seq: 1,
		}).finish(true);
		h.controller.begin({
			kind: "kept",
			eventId: "notify:cnv-1:2",
			profiles: LOCAL,
			organization: "org-local",
			conversation: "cnv-1",
			seq: 2,
		}).finish(true);
		h.controller.begin({
			kind: "kept",
			eventId: "notify:cnv-2:1",
			profiles: new Set(["ssh-build"]),
			organization: "org-build",
			conversation: "cnv-2",
			seq: 1,
		}).finish(true);
		expect(h.directWatchStarts).toHaveBeenCalledTimes(1);
		expect(h.directWatchStops).not.toHaveBeenCalled();

		// Read cnv-1 through seq 1 and cnv-2 through seq 1: cnv-1:2 stays unread.
		h.setDirect({
			rows: [
				{ profile: LOCAL_BACKEND_PROFILE, organization: "org-local", conversation: "cnv-1", newestSeq: 2, lastReadSeq: 1, unread: 1, asking: 0 },
				{ profile: "ssh-build", organization: "org-build", conversation: "cnv-2", newestSeq: 1, lastReadSeq: 1, unread: 0, asking: 0 },
			],
			completeProfiles: new Set([LOCAL_BACKEND_PROFILE, "ssh-build"]),
		});
		expect(h.withdraw).toHaveBeenCalledTimes(1);
		expect(h.withdraw).toHaveBeenLastCalledWith(["notify:cnv-1:1", "notify:cnv-2:1"]);
		expect(h.directWatchStops).not.toHaveBeenCalled();

		// Reading cnv-1 through seq 2 withdraws the last kept alert and releases the watch.
		h.setDirect({
			rows: [
				{ profile: LOCAL_BACKEND_PROFILE, organization: "org-local", conversation: "cnv-1", newestSeq: 2, lastReadSeq: 2, unread: 0, asking: 0 },
				{ profile: "ssh-build", organization: "org-build", conversation: "cnv-2", newestSeq: 1, lastReadSeq: 1, unread: 0, asking: 0 },
			],
			completeProfiles: new Set([LOCAL_BACKEND_PROFILE, "ssh-build"]),
		});
		expect(h.withdraw).toHaveBeenLastCalledWith(["notify:cnv-1:2"]);
		expect(h.directWatchStops).toHaveBeenCalledTimes(1);
	});

	it("does not settle a summary alert until its own profile starts and completes a post-summary read", () => {
		const h = harness();
		// An in-flight ask (#2) already started on local before the summary arrived.
		h.setDirect({
			rows: [
				{ profile: LOCAL_BACKEND_PROFILE, organization: "org-local", conversation: "cnv-1", newestSeq: 5, lastReadSeq: 5, unread: 0, asking: 0 },
			],
			completeProfiles: LOCAL,
			profileReads: {
				[LOCAL_BACKEND_PROFILE]: { started: 2, completed: 1 },
				"ssh-other": { started: 1, completed: 1 },
			},
		});
		h.controller.begin({
			kind: "summary",
			eventId: "notify:cnv-1:5",
			profiles: LOCAL,
			organization: "org-local",
			conversation: "cnv-1",
			seq: 5,
		}).finish(true);
		expect(h.withdraw).not.toHaveBeenCalled();

		// Another server's update or completion of the pre-summary in-flight ask (#2) does NOT settle local's summary.
		h.setDirect({
			rows: [
				{ profile: LOCAL_BACKEND_PROFILE, organization: "org-local", conversation: "cnv-1", newestSeq: 5, lastReadSeq: 5, unread: 0, asking: 0 },
			],
			completeProfiles: LOCAL,
			profileReads: {
				[LOCAL_BACKEND_PROFILE]: { started: 2, completed: 2 },
				"ssh-other": { started: 3, completed: 3 },
			},
		});
		expect(h.withdraw).not.toHaveBeenCalled();

		// A fresh post-summary read (#3) shows the unread message in cnv-2 -> stays.
		h.setDirect({
			rows: [
				{ profile: LOCAL_BACKEND_PROFILE, organization: "org-local", conversation: "cnv-1", newestSeq: 5, lastReadSeq: 5, unread: 0, asking: 0 },
				{ profile: LOCAL_BACKEND_PROFILE, organization: "org-local", conversation: "cnv-2", newestSeq: 10, lastReadSeq: 9, unread: 1, asking: 0 },
			],
			completeProfiles: LOCAL,
			profileReads: {
				[LOCAL_BACKEND_PROFILE]: { started: 3, completed: 3 },
			},
		});
		expect(h.withdraw).not.toHaveBeenCalled();

		// Once cnv-2 is read, the summary withdraws.
		h.setDirect({
			rows: [
				{ profile: LOCAL_BACKEND_PROFILE, organization: "org-local", conversation: "cnv-1", newestSeq: 5, lastReadSeq: 5, unread: 0, asking: 0 },
				{ profile: LOCAL_BACKEND_PROFILE, organization: "org-local", conversation: "cnv-2", newestSeq: 10, lastReadSeq: 10, unread: 0, asking: 0 },
			],
			completeProfiles: LOCAL,
			profileReads: {
				[LOCAL_BACKEND_PROFILE]: { started: 4, completed: 4 },
			},
		});
		expect(h.withdraw).toHaveBeenCalledWith(["notify:cnv-1:5"]);
	});

	it("preserves tracking and direct watch across duplicate eventIds from aliased SSH feeds", () => {
		const h = harness();
		h.setDirect({
			rows: [
				{ profile: "ssh-build", organization: "org-build", conversation: "cnv-1", newestSeq: 1, lastReadSeq: 0, unread: 1, asking: 0 },
			],
			completeProfiles: new Set(["ssh-build"]),
		});
		// Sequential duplicate (first accepted, second duplicate-event -> finish(false)).
		const first = h.controller.begin({
			kind: "kept",
			eventId: "notify:cnv-1:1",
			profiles: new Set(["ssh-build"]),
			organization: "org-build",
			conversation: "cnv-1",
			seq: 1,
		});
		first.finish(true);
		const second = h.controller.begin({
			kind: "kept",
			eventId: "notify:cnv-1:1",
			profiles: new Set(["ssh-build-alias"]),
			organization: "org-build",
			conversation: "cnv-1",
			seq: 1,
		});
		second.finish(false);
		expect(h.controller.size()).toBe(1);
		expect(h.directWatchStops).not.toHaveBeenCalled();

		// Overlapping duplicate (second finishes false after first finishes true).
		const a = h.controller.begin({
			kind: "kept",
			eventId: "notify:cnv-1:2",
			profiles: new Set(["ssh-build-alias"]),
			organization: "org-build",
			conversation: "cnv-1",
			seq: 2,
		});
		const b = h.controller.begin({
			kind: "kept",
			eventId: "notify:cnv-1:2",
			profiles: new Set(["ssh-build"]),
			organization: "org-build",
			conversation: "cnv-1",
			seq: 2,
		});
		a.finish(true);
		b.finish(false);
		expect(h.controller.size()).toBe(2);

		// Reading settles both alerts even after duplicate-event refusals.
		h.setDirect({
			rows: [
				{ profile: "ssh-build", organization: "org-build", conversation: "cnv-1", newestSeq: 2, lastReadSeq: 2, unread: 0, asking: 0 },
			],
			completeProfiles: new Set(["ssh-build"]),
		});
		expect(h.withdraw).toHaveBeenCalledWith(["notify:cnv-1:1", "notify:cnv-1:2"]);
		expect(h.directWatchStops).toHaveBeenCalledTimes(1);
	});

	it("handles single-agent limit notices across stale working, resting exit, and Claude terminal_dialog input", () => {
		const h = harness();
		// Desktop Hmux is momentarily still "working" when the backend notice arrives.
		h.setWait({ displayStates: { "agent-a": "working" } });
		h.controller.begin({
			kind: "limit",
			eventId: "notify:n.lim1",
			agentId: "agent-a",
			waiting: false,
		}).finish(true);
		expect(h.withdraw).not.toHaveBeenCalled();

		// Desktop observes the limit state, then cached reset expires -> Claude terminal_dialog "input".
		h.setWait({ displayStates: { "agent-a": "limit" } });
		h.setWait({ displayStates: { "agent-a": "input" } });
		// Resting flash "exited" before recovery facts land keeps the alert.
		h.setWait({ displayStates: { "agent-a": "exited" } });
		expect(h.withdraw).not.toHaveBeenCalled();

		// Person switches account / resumes -> working -> withdrawn.
		h.setWait({ displayStates: { "agent-a": "working" } });
		expect(h.withdraw).toHaveBeenCalledWith(["notify:n.lim1"]);

		// Limit notice arriving while already at a Claude terminal_dialog ("input") settles on resume.
		h.setWait({ displayStates: { "agent-a": "input" } });
		h.controller.begin({
			kind: "limit",
			eventId: "notify:n.limDialog",
			agentId: "agent-a",
			waiting: false,
		}).finish(true);
		expect(h.withdraw).toHaveBeenCalledTimes(1);
		h.setWait({ displayStates: { "agent-a": "working" } });
		expect(h.withdraw).toHaveBeenLastCalledWith(["notify:n.limDialog"]);
	});

	it("handles auto-waiting limit notices only after the agent resumes working", () => {
		const h = harness();
		h.setWait({ displayStates: { "agent-a": "waiting" } });
		h.controller.begin({
			kind: "limit",
			eventId: "notify:n.lim2",
			agentId: "agent-a",
			waiting: true,
		}).finish(true);
		expect(h.withdraw).not.toHaveBeenCalled();
		h.setWait({ displayStates: { "agent-a": "working" } });
		expect(h.withdraw).toHaveBeenCalledWith(["notify:n.lim2"]);
	});

	it("withdraws only the older answer alert when readMarks pass it while keeping a newer unread answer", () => {
		const h = harness();
		h.controller.begin({
			kind: "answer",
			eventId: "notify:t.111",
			agentId: "agent-a",
			terminalEpoch: "epoch-1",
			turns: 1,
		}).finish(true);
		h.controller.begin({
			kind: "answer",
			eventId: "notify:t.222",
			agentId: "agent-a",
			terminalEpoch: "epoch-1",
			turns: 2,
		}).finish(true);

		h.setMarks({ "agent-a": { "epoch-1": 1 } });
		expect(h.withdraw).toHaveBeenCalledTimes(1);
		expect(h.withdraw).toHaveBeenCalledWith(["notify:t.111"]);
		expect(h.controller.size()).toBe(1);

		h.setMarks({ "agent-a": { "epoch-1": 2 } });
		expect(h.withdraw).toHaveBeenCalledTimes(2);
		expect(h.withdraw).toHaveBeenLastCalledWith(["notify:t.222"]);
		expect(h.controller.size()).toBe(0);
	});

	it("evicts oldest entries beyond maxTracked and cleans up without withdrawing on stop", () => {
		const h = harness(2);
		h.setWait({ displayStates: { a: "blocked", b: "blocked", c: "blocked" } });
		h.controller.begin({ kind: "wait", eventId: "e-1", agentId: "a", wait: "approval" }).finish(true);
		h.controller.begin({ kind: "wait", eventId: "e-2", agentId: "b", wait: "approval" }).finish(true);
		h.controller.begin({ kind: "wait", eventId: "e-3", agentId: "c", wait: "approval" }).finish(true);
		expect(h.controller.size()).toBe(2);

		// e-1 was evicted, so settling a does not withdraw it.
		h.setWait({ displayStates: { a: "working", b: "blocked", c: "blocked" } });
		expect(h.withdraw).not.toHaveBeenCalled();

		h.controller.stop();
		expect(h.controller.size()).toBe(0);
		expect(h.withdraw).not.toHaveBeenCalled();
	});
});
