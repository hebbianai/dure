import { describe, expect, it, vi } from "vitest";
import {
	type DureAgentNoticeEventV1,
	subscribeDureAgentNotices,
} from "@/lib/ipc/dureAgentNotices";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

function envelope(result: Record<string, unknown>) {
	return {
		schemaVersion: 1,
		backendId: "backend-local",
		backendGeneration: "generation-1",
		routeAuthority: testDureBackendRouteAuthority(
			"backend-local",
			"generation-1",
		),
		result,
	};
}

function event(body: Record<string, unknown>) {
	return {
		schemaVersion: 1,
		kind: "event",
		subscriptionId: "agent-notices-1",
		backendId: "backend-local",
		backendGeneration: "generation-1",
		event: {
			schemaVersion: 1,
			topic: "phone_hub.notices",
			subscriptionRequestId: "request-1",
			...body,
		},
	};
}

const SUBSCRIBER = `s.${"a".repeat(32)}`;

function notice(sender: unknown = null, extra: Record<string, unknown> = {}) {
	return {
		subscriber: SUBSCRIBER,
		notice: { id: "n.1", text: "Build is green", sender },
		...extra,
	};
}

function subscribe(
	invokeCommand: (command: string) => Promise<unknown>,
	channel = { onmessage: (_message: unknown) => {} },
) {
	const events: DureAgentNoticeEventV1[] = [];
	const opened = subscribeDureAgentNotices(
		"local",
		(next) => events.push(next),
		{
			invokeCommand,
			channelFactory: () => channel,
			subscriptionId: () => "agent-notices-1",
		},
	);
	return { events, opened, channel };
}

describe("subscribeDureAgentNotices", () => {
	it("opens the backend's notice feed and reads each notice with its subscriber", async () => {
		const channel = { onmessage: (_message: unknown) => {} };
		const invokeCommand = vi.fn(async (command: string) => {
			if (command === "dure_backend_subscribe") {
				return envelope({ schemaVersion: 1, subscriber: SUBSCRIBER });
			}
			if (command === "dure_backend_unsubscribe") return true;
			throw new Error(command);
		});
		const { events, opened } = subscribe(invokeCommand, channel);
		const subscription = await opened;
		expect(invokeCommand).toHaveBeenCalledWith("dure_backend_subscribe", {
			route: { kind: "selected", profileId: "local" },
			subscriptionId: "agent-notices-1",
			operation: "phone_hub.notices.subscribe",
			body: { schemaVersion: 1 },
			channel,
		});
		const sender = {
			agentId: "agent-1",
			key: "session-1",
			name: "Builder",
			project: "dure",
		};
		channel.onmessage(event(notice(sender)));
		channel.onmessage(event(notice(null)));
		channel.onmessage(event({ resync: true }));
		expect(events).toEqual([
			{
				kind: "notice",
				id: "n.1",
				text: "Build is green",
				subscriber: SUBSCRIBER,
				sender,
				kept: null,
			},
			{
				kind: "notice",
				id: "n.1",
				text: "Build is green",
				subscriber: SUBSCRIBER,
				sender: null,
				kept: null,
			},
			{ kind: "resync" },
		]);
		await subscription?.close();
	});

	it("reads a kept notice, whose id is its place in the conversation, with where it is kept", async () => {
		const channel = { onmessage: (_message: unknown) => {} };
		const { events, opened } = subscribe(
			async (command) =>
				command === "dure_backend_subscribe"
					? envelope({ schemaVersion: 1, subscriber: SUBSCRIBER })
					: true,
			channel,
		);
		await opened;
		const id = `cnv-${"a".repeat(32)}:9`;
		channel.onmessage(
			event({
				subscriber: SUBSCRIBER,
				notice: {
					id,
					text: "Done",
					sender: null,
					kept: { organizationId: "org-1", conversation: id.slice(0, -2), seq: 9 },
				},
			}),
		);
		// A place out of shape is read as not kept: the notice is still shown.
		for (const place of [
			{ organizationId: "org-1" },
			{ organizationId: "org 1", conversation: id.slice(0, -2) },
			{ organizationId: 7, conversation: id.slice(0, -2) },
			"org-1",
		]) {
			channel.onmessage(
				event({
					subscriber: SUBSCRIBER,
					notice: { id, text: "Done", sender: null, kept: place },
				}),
			);
		}
		expect(events).toMatchObject([
			{
				kind: "notice",
				id,
				kept: { organization: "org-1", conversation: id.slice(0, -2), seq: 9 },
			},
			{ kind: "notice", id, kept: null },
			{ kind: "notice", id, kept: null },
			{ kind: "notice", id, kept: null },
			{ kind: "notice", id, kept: null },
		]);
	});

	it("reads the optional turn of an answer notice and ignores malformed or non-answer turns", async () => {
		const channel = { onmessage: (_message: unknown) => {} };
		const { events, opened } = subscribe(
			async (command) =>
				command === "dure_backend_subscribe"
					? envelope({ schemaVersion: 1, subscriber: SUBSCRIBER })
					: true,
			channel,
		);
		await opened;
		const answerId = `t.${"a".repeat(32)}`;
		const longChatEpoch = `${"s".repeat(255)}:${"t".repeat(256)}`; // 512 bytes, matching MAX_AGENT_READ_MARK_EPOCH_BYTES
		channel.onmessage(
			event({
				subscriber: SUBSCRIBER,
				notice: {
					id: answerId,
					text: "All green",
					sender: null,
					kept: null,
					turn: { terminalEpoch: "epoch-1", turns: 3 },
				},
			}),
		);
		channel.onmessage(
			event({
				subscriber: SUBSCRIBER,
				notice: {
					id: answerId,
					text: "All green",
					sender: null,
					kept: null,
					turn: { terminalEpoch: longChatEpoch, turns: 4 },
				},
			}),
		);
		// Malformed turns on an answer notice or any turn on a non-answer notice are ignored without losing the notice.
		for (const bad of [
			{ id: answerId, turn: { terminalEpoch: "", turns: 3 } },
			{ id: answerId, turn: { terminalEpoch: "epoch-1", turns: 0 } },
			{ id: answerId, turn: { terminalEpoch: "epoch-1", turns: -1 } },
			{ id: answerId, turn: { terminalEpoch: "e".repeat(513), turns: 1 } },
			{ id: answerId, turn: { terminalEpoch: "bad\nepoch", turns: 1 } },
			{ id: answerId, turn: "epoch-1" },
			{ id: "n.1", turn: { terminalEpoch: "epoch-1", turns: 3 } },
		]) {
			channel.onmessage(
				event({
					subscriber: SUBSCRIBER,
					notice: { text: "All green", sender: null, kept: null, ...bad },
				}),
			);
		}
		expect(events).toEqual([
			{
				kind: "notice",
				id: answerId,
				text: "All green",
				subscriber: SUBSCRIBER,
				sender: null,
				kept: null,
				turn: { terminalEpoch: "epoch-1", turns: 3 },
			},
			{
				kind: "notice",
				id: answerId,
				text: "All green",
				subscriber: SUBSCRIBER,
				sender: null,
				kept: null,
				turn: { terminalEpoch: longChatEpoch, turns: 4 },
			},
			...Array.from({ length: 6 }, () => ({
				kind: "notice",
				id: answerId,
				text: "All green",
				subscriber: SUBSCRIBER,
				sender: null,
				kept: null,
			})),
			{
				kind: "notice",
				id: "n.1",
				text: "All green",
				subscriber: SUBSCRIBER,
				sender: null,
				kept: null,
			},
		]);
	});

	it("keeps the whole English notice on any invalid limit fact", async () => {
		const { events, opened, channel } = subscribe(async () =>
			envelope({ schemaVersion: 1, subscriber: SUBSCRIBER }),
		);
		const subscription = await opened;
		const sender = { agentId: "a", key: "seat", name: "Alice" };
		const base = { id: "n.1", text: "English fallback", sender };
		const good = { window: "weekly", scope: { kind: "model", name: "Fable" }, count: 2, account: "Work", resetsAtMs: 1000, waiting: 1 };
		const invalid = [
			{ window: "annual" }, { account: "a".repeat(81) }, { count: 0 }, { count: 65536 },
			{ scope: { kind: "unknown", name: "Other" } }, { waiting: 3 }, { waiting: -1 },
			{ resetsAtMs: undefined }, { resetsAtMs: Number.MAX_SAFE_INTEGER }, { account: null },
		];
		for (const limit of [good, ...invalid.map((bad) => ({ ...good, ...bad }))]) {
			channel.onmessage(event({ subscriber: SUBSCRIBER, notice: { ...base, limit } }));
		}
		const normal = { ...base, kind: "notice", subscriber: SUBSCRIBER, kept: null };
		expect(events).toEqual([{ ...normal, limit: good }, ...invalid.map(() => normal)]);
		await subscription?.close();
	});

	it("reads the v1 text and Work target even with a summary count", async () => {
		const { events, opened, channel } = subscribe(async () =>
			envelope({ schemaVersion: 1, subscriber: SUBSCRIBER }),
		);
		const subscription = await opened;
		const kept = { organizationId: "org-1", conversation: "cnv-1" };
		const text = "3 new messages in Work";
		for (const summaryCount of [3, -1, "2", undefined]) {
			channel.onmessage(event({
				subscriber: SUBSCRIBER,
				notice: { id: "cnv-1:3", text, kept, summaryCount },
			}));
		}
		const place = { organization: "org-1", conversation: "cnv-1" };
		const normal = { kind: "notice", id: "cnv-1:3", text, kept: place, sender: null, subscriber: SUBSCRIBER };
		expect(events).toEqual([{ ...normal, summaryCount: 3 }, normal, normal, normal]);
		await subscription?.close();
	});

	it("ends its trust in a notice without a subscriber, an id or a sane sender", async () => {
		for (const malformed of [
			notice(null, { subscriber: undefined }),
			notice(null, { subscriber: "s 1" }),
			{
				subscriber: SUBSCRIBER,
				notice: { id: "n 1", text: "x", sender: null },
			},
			{ subscriber: SUBSCRIBER, notice: { id: "n.1", text: 1, sender: null } },
			{ resync: true, ...notice(null) },
			{},
		]) {
			const channel = { onmessage: (_message: unknown) => {} };
			const { events, opened } = subscribe(async (command) => {
				if (command === "dure_backend_subscribe") {
					return envelope({ schemaVersion: 1, subscriber: SUBSCRIBER });
				}
				return true;
			}, channel);
			await opened;
			channel.onmessage(event(malformed));
			expect(
				events.map((next) => next.kind),
				JSON.stringify(malformed),
			).toEqual(["error"]);
		}
	});

	it("reads a backend that does not take notices as no feed", async () => {
		const { opened } = subscribe(async () => {
			throw {
				code: "backend_operation_unsupported",
				message: "backend operation is unsupported",
			};
		});
		await expect(opened).resolves.toBeNull();

		const failing = subscribe(async () => {
			throw { code: "backend_transport_unavailable", message: "down" };
		});
		await expect(failing.opened).rejects.toMatchObject({
			code: "backend_transport_unavailable",
		});
	});

	it("reads a sender out of shape as no sender, and keeps the notice", async () => {
		const longId = `agent-workflow-${"f".repeat(64)}`;
		const channel = { onmessage: (_message: unknown) => {} };
		const { events, opened } = subscribe(async (command) => {
			if (command === "dure_backend_subscribe") {
				return envelope({ schemaVersion: 1, subscriber: SUBSCRIBER });
			}
			return true;
		}, channel);
		await opened;
		channel.onmessage(
			event(notice({ agentId: longId, key: longId, name: "Workflow" })),
		);
		for (const unread of [
			{ agentId: "agent-1", key: "session-1" },
			{ agentId: "agent 1", key: "session-1", name: "x" },
			{ agentId: "a".repeat(161), key: "session-1", name: "x" },
			{ agentId: "agent-1", key: "session 1", name: "x" },
			{ agentId: "agent-1", key: "session-1", name: "x", project: 1 },
		]) {
			channel.onmessage(event(notice(unread)));
		}
		expect(events.map((next) => next.kind === "notice" && next.sender)).toEqual(
			[
				{ agentId: longId, key: longId, name: "Workflow" },
				null,
				null,
				null,
				null,
				null,
			],
		);
	});

	it("refuses an opening that names no subscriber", async () => {
		const { opened } = subscribe(async (command) => {
			if (command === "dure_backend_subscribe") {
				return envelope({ schemaVersion: 1 });
			}
			return true;
		});
		await expect(opened).rejects.toMatchObject({
			code: "agent_notices_response_invalid",
		});
	});
});
