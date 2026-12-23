import { beforeEach, describe, expect, it, vi } from "vitest";
import type { FolderQuestion } from "@/lib/ipc/dureFolderQuestions";
import { answerFolderQuestion, folderTrustNames, trustedOutcome, waitingSchedules } from "./folderQuestions";

const ipc = vi.hoisted(() => ({
	give: vi.fn(async (_scope: unknown) => undefined),
	settle: vi.fn(
		async (operationId: string, _outcome: string): Promise<Record<string, unknown>> => ({
			state: "succeeded",
			plan: { agentId: `agent-of-${operationId}` },
		}),
	),
}));
vi.mock("@/lib/ipc/dureFolderQuestions", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureFolderQuestions")>()),
	giveFolderTrust: ipc.give,
	settleFolderQuestion: ipc.settle,
}));

const question = (patch: Partial<FolderQuestion> = {}): FolderQuestion => ({
	operationId: "start-1",
	folder: "/work/cedar",
	provider: "antigravity",
	account: null,
	agentName: "review",
	askedBy: null,
	askedAtMs: 1,
	accountGone: false,
	schedule: null,
	...patch,
});

beforeEach(() => vi.clearAllMocks());

describe("the schedules that wait", () => {
	it("are each counted once, by the agent of the oldest run that asks", () => {
		const nightly = { id: "nightly", name: "Nightly review" };
		const waiting = waitingSchedules([
			question({ agentId: "a", schedule: nightly, askedAtMs: 5 }),
			question({ agentId: "b", schedule: nightly, askedAtMs: 6 }),
			question({ agentId: "c" }),
			question({ schedule: { id: "weekly", name: "Weekly" } }),
		]);
		expect([...waiting]).toEqual([
			["a", { scheduleId: "nightly", name: "Nightly review", provider: "antigravity", sinceMs: 5 }],
		]);
	});
});

describe("the person's answer to a folder question", () => {
	it("follows a phone's Trust by the receipts the app hands on", () => {
		const started = (agentId: string) => ({ state: "succeeded", plan: { agentId } });
		expect(trustedOutcome([started("a"), undefined, started("b")])).toEqual({
			kind: "started",
			agentIds: ["a", "b"],
		});
		expect(trustedOutcome([undefined, started("b")])).toEqual({ kind: "failed" });
	});

	it("trusts the folder before the start goes on", async () => {
		const own = question();
		await expect(answerFolderQuestion(own, true, [own])).resolves.toEqual({
			kind: "started",
			agentIds: ["agent-of-start-1"],
		});
		expect(ipc.give).toHaveBeenCalledWith(own);
		expect(ipc.give.mock.invocationCallOrder[0]).toBeLessThan(
			ipc.settle.mock.invocationCallOrder[0] ?? 0,
		);
	});

	it("ends only that start on Don't trust, and trusts nothing", async () => {
		const own = question();
		await expect(
			answerFolderQuestion(own, false, [own, question({ operationId: "start-2" })]),
		).resolves.toEqual({ kind: "ended" });
		expect(ipc.settle.mock.calls).toEqual([["start-1", "end"]]);
		expect(ipc.give).not.toHaveBeenCalled();
	});

	it("starts nothing when the trust couldn't be written", async () => {
		ipc.give.mockRejectedValueOnce(new Error("changed meanwhile"));
		const own = question();
		await expect(answerFolderQuestion(own, true, [own])).rejects.toThrow("changed meanwhile");
		expect(ipc.settle).not.toHaveBeenCalled();
	});

	it("lets only the starts of the same provider and account look again", async () => {
		const own = question();
		const same = question({ operationId: "start-2" });
		await answerFolderQuestion(own, true, [
			own,
			same,
			question({ operationId: "start-3", account: "work" }),
			question({ operationId: "start-4", provider: "claude" }),
		]);
		expect(ipc.settle.mock.calls).toEqual([
			["start-1", "go_on"],
			["start-2", "go_on"],
		]);
	});

	it("tells a folder that is still untrusted from a start that failed", async () => {
		const own = question();
		ipc.settle.mockResolvedValueOnce({
			state: "retry_required",
			recovery: { error_code: "agent_spawn_waiting_for_folder_trust" },
		});
		await expect(answerFolderQuestion(own, true, [own])).resolves.toEqual({ kind: "still_untrusted" });
		ipc.settle.mockResolvedValueOnce({ state: "failed" });
		await expect(answerFolderQuestion(own, true, [own])).resolves.toEqual({ kind: "failed" });
	});
});

describe("what the card names", () => {
	it("names an account as the person did, and by its folder where the app lists none", () => {
		const accounts = [
			{ id: "1", provider: "antigravity" as const, name: "Work", dir: "/dure/accounts/agy-1" },
		];
		expect(folderTrustNames({ provider: "antigravity", account: "agy-1" }, accounts).account).toBe("Work");
		expect(folderTrustNames({ provider: "antigravity", account: "agy-2" }, accounts).account).toBe("agy-2");
		expect(folderTrustNames({ provider: "antigravity", account: null }, accounts).account).toBeUndefined();
	});
});
