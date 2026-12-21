// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
	TeamAnswer,
	TeamQuery,
	TeamRefused,
} from "@/lib/team/client/contract";
import type {
	DirectConversation,
	DirectConversationsState,
} from "@/lib/team/direct/directConversations";
import type { TeamMessage } from "@/lib/team/teamModel";

const mocks = vi.hoisted(() => ({
	query:
		vi.fn<
			(
				organization: string,
				query: TeamQuery,
			) => Promise<TeamAnswer | TeamRefused>
		>(),
	phones: vi.fn(async () => []),
}));
vi.mock("@/lib/team/direct/appDirectConversations", () => ({
	directConversations: () => ({
		workspaceOf: () => ({
			organization: "org",
			person: "person",
			client: { query: mocks.query },
		}),
	}),
}));
vi.mock("@/lib/ipc/system", () => ({ hubDevices: mocks.phones }));
vi.mock("@/components/settings/useServerPhones", () => ({
	useServerPhones: () => ({ loaded: true, rows: [] }),
}));
import { useFirstStartFacts } from "./useFirstStartFacts";

const row = (
	seq: number,
	conversation = "conversation",
): DirectConversation => ({
	key: `backend\n${conversation}`,
	source: { profile: "backend" },
	conversation,
	kind: "dm",
	with: [{ principal: "agent", kind: "agent", agentId: "agent-id" }],
	newest: { seq, atMs: seq, author: "agent", text: "Answer", files: 0 },
	unread: 1,
	lastReadSeq: 1,
	notSent: false,
});
const message = (seq: number, author: string): TeamMessage => ({
	id: `message-${seq}`,
	conversation: "conversation",
	seq,
	author,
	body: "words",
	mentions: [],
	clientId: seq === 1 ? "start-operation" : `reply-${seq}`,
	createdAtMs: seq,
	replies: 0,
});
const page = (messages: TeamMessage[], more = false): TeamAnswer => ({
	answer: "messages",
	messages,
	more,
});
const direct = (rows: DirectConversation[]): DirectConversationsState => ({
	rows,
	unread: 1,
	asking: 0,
	more: false,
	sources: [{ profile: "backend", state: "ready", notSent: [] }],
});
const read = (state: DirectConversationsState) =>
	useFirstStartFacts(state, { started: true, hasAgents: true, visible: true });

beforeEach(() => {
	mocks.query.mockReset();
	mocks.phones.mockClear();
});
afterEach(cleanup);

describe("first-start transcript reads", () => {
	it("reads only new messages on the next update and carries the prior answer into a reply", async () => {
		mocks.query.mockResolvedValueOnce(
			page([message(1, "person"), message(2, "agent")]),
		);
		const hook = renderHook(read, { initialProps: direct([row(2)]) });
		await waitFor(() =>
			expect(hook.result.current.rows[0]?.facts?.replied).toBe(false),
		);
		mocks.query.mockResolvedValueOnce(page([message(3, "person")]));
		hook.rerender(direct([row(3)]));
		await waitFor(() => expect(hook.result.current.replied).toBe(true));
		expect(mocks.query).toHaveBeenCalledTimes(2);
		expect(mocks.query.mock.calls.map(([, query]) => query)).toEqual([
			{
				read: "timeline",
				conversation: "conversation",
				range: { after: 0 },
				limit: 100,
			},
			{
				read: "timeline",
				conversation: "conversation",
				range: { after: 2 },
				limit: 100,
			},
		]);
		hook.rerender(direct([row(4), row(2, "another")]));
		await act(async () => {});
		expect(mocks.query).toHaveBeenCalledTimes(2);
		expect(hook.result.current.replied).toBe(true);
	});
	it("stops before reading another conversation once a reply is found", async () => {
		mocks.query.mockResolvedValueOnce(
			page([message(1, "person"), message(2, "agent"), message(3, "person")]),
		);
		const hook = renderHook(read, {
			initialProps: direct([row(3), row(2, "another")]),
		});
		await waitFor(() => expect(hook.result.current.replied).toBe(true));
		expect(mocks.query).toHaveBeenCalledOnce();
		hook.rerender(direct([row(5, "another")]));
		await act(async () => {});
		expect(mocks.query).toHaveBeenCalledOnce();
		expect(hook.result.current.replied).toBe(true);
	});
	it("waits for an in-flight read before advancing the same conversation cursor", async () => {
		let finish!: (answer: TeamAnswer) => void;
		mocks.query.mockImplementationOnce(
			() =>
				new Promise((resolve) => {
					finish = resolve;
				}),
		);
		const hook = renderHook(read, { initialProps: direct([row(2)]) });
		await waitFor(() => expect(mocks.query).toHaveBeenCalledOnce());
		hook.rerender(direct([row(3)]));
		mocks.query.mockResolvedValueOnce(page([message(3, "agent")]));
		await act(async () => {
			finish(page([message(1, "person"), message(2, "agent")]));
		});
		await waitFor(() => expect(mocks.query).toHaveBeenCalledTimes(2));
		expect(mocks.query.mock.calls[1]?.[1]).toMatchObject({
			range: { after: 2 },
		});
		expect(hook.result.current.rows[0]?.facts).toEqual({
			answered: true,
			replied: false,
		});
	});
	it("keeps skipped history unknown and advances from the last page already read", async () => {
		mocks.query.mockResolvedValueOnce(
			page([message(1, "person"), message(2, "agent")], true),
		);
		mocks.query.mockResolvedValueOnce(page([message(200, "agent")], true));
		const hook = renderHook(read, { initialProps: direct([row(200)]) });
		await waitFor(() =>
			expect(hook.result.current.rows[0]?.facts?.answered).toBe(true),
		);
		expect(hook.result.current.rows[0]?.facts?.replied).toBeUndefined();
		mocks.query.mockResolvedValueOnce(page([message(201, "agent")]));
		hook.rerender(direct([row(201)]));
		await waitFor(() => expect(mocks.query).toHaveBeenCalledTimes(3));
		expect(mocks.query.mock.calls[2]?.[1]).toMatchObject({
			range: { after: 200 },
		});
		expect(hook.result.current.rows[0]?.facts?.replied).toBeUndefined();
	});
	it("does not mistake a person message in overlapping pages for a reply to a later answer", async () => {
		mocks.query.mockResolvedValueOnce(
			page(
				[message(1, "person"), message(60, "person"), message(100, "agent")],
				true,
			),
		);
		mocks.query.mockResolvedValueOnce(
			page(
				[message(60, "person"), message(100, "agent"), message(101, "agent")],
				true,
			),
		);
		const hook = renderHook(read, { initialProps: direct([row(101)]) });
		await waitFor(() =>
			expect(hook.result.current.rows[0]?.facts?.answered).toBe(true),
		);
		expect(hook.result.current.replied).toBe(false);
		expect(hook.result.current.rows[0]?.facts?.replied).toBeUndefined();
	});
});
