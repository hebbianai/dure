import { afterEach, describe, expect, it, vi } from "vitest";
import {
	installAgentNoticeFeed,
	noticeSenderAgentId,
	showBackendNotice,
} from "@/lib/agents/agentNoticeFeed";
import type {
	DureAgentNoticeEventV1,
	DureAgentNoticeV1,
} from "@/lib/ipc/dureAgentNotices";
import { useStore } from "@/store";

const SUBSCRIBER = `s.${"b".repeat(32)}`;

function notice(sender: DureAgentNoticeV1["sender"]): DureAgentNoticeV1 {
	return {
		kind: "notice",
		id: "n.7",
		text: "Tests pass",
		subscriber: SUBSCRIBER,
		sender,
	};
}

const initialAgents = useStore.getState().agents;
afterEach(() => useStore.setState({ agents: initialAgents }));

function withAgents(agents: { id: string; sessionId: string }[]) {
	useStore.setState({
		agents: agents as unknown as ReturnType<typeof useStore.getState>["agents"],
	});
}

describe("noticeSenderAgentId", () => {
	it("names the app's agent by the backend's id, else by the session its key names", () => {
		withAgents([
			{ id: "agent-1", sessionId: "session-1" },
			{ id: "agent-2", sessionId: "session-2" },
		]);
		const from = (agentId: string, key: string) =>
			noticeSenderAgentId(notice({ agentId, key, name: "x" }));
		expect(from("agent-1", "session-9")).toBe("agent-1");
		expect(from("agent-unknown", "session-2")).toBe("agent-2");
		expect(from("agent-unknown", "session-9")).toBeNull();
		expect(noticeSenderAgentId(notice(null))).toBeNull();
		// Two agents on one session name neither.
		withAgents([
			{ id: "agent-1", sessionId: "session-1" },
			{ id: "agent-3", sessionId: "session-1" },
		]);
		expect(from("agent-unknown", "session-1")).toBeNull();
	});
});

describe("showBackendNotice", () => {
	it("shows the notice as today's message and answers under its subscriber", async () => {
		withAgents([{ id: "agent-1", sessionId: "session-1" }]);
		const notify = vi.fn(async () => ({
			agent: null,
			desktop: { status: "shown" as const },
			phone: { status: "not_sent" as const, reason: "unsupported" as const },
		}));
		const answer = vi.fn(async () => {});
		await showBackendNotice(
			notice({ agentId: "agent-1", key: "session-1", name: "Builder" }),
			{ notify, answer } as never,
		);
		expect(notify).toHaveBeenCalledWith("agent-1", "message", "Tests pass", {
			eventId: "notify:n.7",
		});
		expect(answer).toHaveBeenCalledWith({
			notice: "n.7",
			subscriber: SUBSCRIBER,
			status: "shown",
		});

		const muted = vi.fn(async () => ({
			agent: null,
			desktop: { status: "not_sent" as const, reason: "muted" as const },
			phone: { status: "not_sent" as const, reason: "muted" as const },
		}));
		await showBackendNotice(notice(null), { notify: muted, answer } as never);
		expect(muted).toHaveBeenCalledWith(null, "message", "Tests pass", {
			eventId: "notify:n.7",
		});
		expect(answer).toHaveBeenLastCalledWith({
			notice: "n.7",
			subscriber: SUBSCRIBER,
			status: "not_sent",
			reason: "muted",
		});

		// An answer that fails is left to the backend's wait.
		const failing = vi.fn(async () => {
			throw new Error("backend gone");
		});
		await expect(
			showBackendNotice(notice(null), { notify, answer: failing } as never),
		).resolves.toBeUndefined();

		// A notification that could not be shown is still answered.
		const broken = vi.fn(async () => {
			throw new Error("no notification center");
		});
		await showBackendNotice(notice(null), { notify: broken, answer } as never);
		expect(answer).toHaveBeenLastCalledWith({
			notice: "n.7",
			subscriber: SUBSCRIBER,
			status: "failed",
			reason: "dispatch-failed",
		});

		// After the feed opened again, the answer goes under the new subscriber.
		const reopened = `s.${"c".repeat(32)}`;
		await showBackendNotice({ ...notice(null), subscriber: reopened }, {
			notify,
			answer,
		} as never);
		expect(answer).toHaveBeenLastCalledWith({
			notice: "n.7",
			subscriber: reopened,
			status: "shown",
		});
	});
});

describe("installAgentNoticeFeed", () => {
	it("follows this computer's own backend only, and shows each notice once", async () => {
		const profiles: string[] = [];
		let deliver: ((event: DureAgentNoticeEventV1) => void) | undefined;
		const subscribe = vi.fn(
			async (
				profileId: string,
				onEvent: (event: DureAgentNoticeEventV1) => void,
			) => {
				profiles.push(profileId);
				deliver = onEvent;
				return { close: async () => {} };
			},
		);
		const shown: DureAgentNoticeV1[] = [];
		const stop = installAgentNoticeFeed(subscribe, async (next) => {
			shown.push(next);
		});
		await vi.waitFor(() => expect(deliver).toBeDefined());
		expect(profiles).toEqual(["local"]);
		deliver?.(notice(null));
		deliver?.({ kind: "resync" });
		expect(shown).toEqual([notice(null)]);
		stop();
	});
});
