import { beforeEach, describe, expect, it, vi } from "vitest";
import { managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import {
	checkConversationWriter,
	conversationWriterCheck,
	conversationWriterHolder,
	conversationWriterRevision,
	pauseConversationWriterChecks,
	useConversationWriterChecks,
} from "./conversationWriterCheck";

const ended = managedAgentFixture({
	id: "lead",
	provider: "claude",
	conversationId: "conversation-1",
	sessionId: "session-lead",
	runtimeBinding: managedBindingFixture({ sessionId: "session-lead" }),
});
const other = { sessionId: "session-moved", workspaceId: "workspace-1" };
const answer = (agent = ended) =>
	conversationWriterCheck(useConversationWriterChecks.getState().checks, agent);

beforeEach(() =>
	useConversationWriterChecks.setState({ checks: {}, holders: {}, revisions: {} }),
);

describe("checkConversationWriter", () => {
	it("is checking until Hmux has answered, then clear when nobody holds it", async () => {
		const readWriter = vi.fn().mockResolvedValue(null);
		const list = vi.fn();
		expect(answer()).toBe("checking");
		const asked = checkConversationWriter(ended, {}, { readWriter, list });
		expect(answer()).toBe("checking");
		await asked;
		expect(answer()).toBe("clear");
		expect(readWriter).toHaveBeenCalledWith({
			providerId: "claude",
			conversationId: "conversation-1",
		});
		expect(list).not.toHaveBeenCalled();
	});

	it("lists the Agent of the session that holds it", async () => {
		const list = vi.fn().mockResolvedValue(true);
		await checkConversationWriter(
			ended,
			{},
			{ readWriter: vi.fn().mockResolvedValue(other), list },
		);
		expect(list).toHaveBeenCalledWith(ended, "conversation-1", other);
		// Listed, it is an Agent like any other: the app's own rule goes on.
		expect(answer()).toBe("clear");
	});

	it.each([
		["nobody can say whose it is", vi.fn().mockResolvedValue(false)],
		["the backend does not answer", vi.fn().mockRejectedValue(new Error("down"))],
	])("is held when %s", async (_why, list) => {
		await checkConversationWriter(
			ended,
			{},
			{ readWriter: vi.fn().mockResolvedValue(other), list },
		);
		expect(answer()).toBe("held");
	});

	it("does not take the Agent's own claim for another session", async () => {
		const list = vi.fn();
		const own = { sessionId: "session-lead", workspaceId: "workspace-1" };
		await checkConversationWriter(
			ended,
			{},
			{ readWriter: vi.fn().mockResolvedValue(own), list },
		);
		expect(answer()).toBe("clear");
		expect(list).not.toHaveBeenCalled();
	});

	it("offers what it did before where this build cannot ask", async () => {
		const readWriter = vi.fn().mockRejectedValue(new Error("command not found"));
		await checkConversationWriter(ended, {}, { readWriter, list: vi.fn() });
		expect(answer()).toBe("clear");
	});

	it("keeps what it knew when a later read fails", async () => {
		const readWriter = vi.fn().mockResolvedValue(other);
		const list = vi.fn().mockResolvedValue(false);
		const again = () =>
			checkConversationWriter(ended, { again: true }, { readWriter, list });
		await again();
		expect(answer()).toBe("held");
		readWriter.mockRejectedValue(new Error("ledger busy"));
		await again();
		// Resume would only be refused: nothing says the holder is gone.
		expect(answer()).toBe("held");
		readWriter.mockResolvedValue(null);
		await again();
		expect(answer()).toBe("clear");
	});

	it("leaves an Agent alone while its own Resume runs", async () => {
		let answerRead: (writer: typeof other | null) => void = () => {};
		const readWriter = vi.fn(
			() => new Promise<typeof other | null>((resolve) => (answerRead = resolve)),
		);
		const list = vi.fn().mockResolvedValue(false);
		// One read is under way when the person presses Resume.
		const asked = checkConversationWriter(ended, {}, { readWriter, list });
		const go = pauseConversationWriterChecks("lead");
		answerRead(other);
		await asked;
		expect(answer()).toBe("checking");
		await checkConversationWriter(ended, { again: true }, { readWriter, list });
		expect(readWriter).toHaveBeenCalledOnce();
		go();
		readWriter.mockResolvedValue(null);
		await checkConversationWriter(ended, { again: true }, { readWriter, list });
		expect(answer()).toBe("clear");
	});

	it("asks once for an ending, and anew when told to", async () => {
		const readWriter = vi.fn().mockResolvedValue(null);
		const list = vi.fn().mockResolvedValue(false);
		await Promise.all([
			checkConversationWriter(ended, {}, { readWriter, list }),
			checkConversationWriter(ended, { again: true }, { readWriter, list }),
		]);
		await checkConversationWriter(ended, {}, { readWriter, list });
		expect(readWriter).toHaveBeenCalledOnce();
		// The account move started its session after this one had ended.
		readWriter.mockResolvedValue(other);
		await checkConversationWriter(ended, { again: true }, { readWriter, list });
		expect(answer()).toBe("held");
	});

	it("says nothing about an Agent of another computer", async () => {
		const elsewhere = {
			...ended,
			runtimeBinding: managedBindingFixture({
				sessionId: "session-lead",
				backendProfileId: "server",
			}),
		};
		const readWriter = vi.fn();
		await checkConversationWriter(elsewhere, {}, { readWriter, list: vi.fn() });
		expect(readWriter).not.toHaveBeenCalled();
		expect(answer(elsewhere)).toBe("clear");
	});

	it("marks a pre-start claim as claimed without calling list, then clears when abandoned (#2416)", async () => {
		const list = vi.fn();
		const readWriter = vi
			.fn()
			.mockResolvedValueOnce({ ...other, running: false })
			.mockResolvedValueOnce(null);
		await checkConversationWriter(ended, {}, { readWriter, list });
		expect(answer()).toBe("claimed");
		expect(list).not.toHaveBeenCalled();
		expect(
			conversationWriterHolder(
				useConversationWriterChecks.getState().holders,
				ended,
			),
		).toBeUndefined();
		const revAfterClaim = conversationWriterRevision(
			useConversationWriterChecks.getState().revisions,
			ended,
		);
		expect(revAfterClaim).toBe(1);

		await checkConversationWriter(ended, { again: true }, { readWriter, list });
		expect(answer()).toBe("clear");
		expect(
			conversationWriterRevision(
				useConversationWriterChecks.getState().revisions,
				ended,
			),
		).toBe(2);
	});

	it("retains the running holder session and workspace IDs while held, and clears them once free (#2415)", async () => {
		const list = vi.fn().mockResolvedValue(false);
		const readWriter = vi
			.fn()
			.mockResolvedValueOnce({ ...other, running: true })
			.mockResolvedValueOnce(null);
		await checkConversationWriter(ended, {}, { readWriter, list });
		expect(answer()).toBe("held");
		expect(
			conversationWriterHolder(
				useConversationWriterChecks.getState().holders,
				ended,
			),
		).toEqual(other);

		await checkConversationWriter(ended, { again: true }, { readWriter, list });
		expect(answer()).toBe("clear");
		expect(
			conversationWriterHolder(
				useConversationWriterChecks.getState().holders,
				ended,
			),
		).toBeUndefined();
	});
});
