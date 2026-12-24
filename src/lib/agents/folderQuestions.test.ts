import { beforeEach, describe, expect, it, vi } from "vitest";
import type { FolderQuestion } from "@/lib/ipc/dureFolderQuestions";
import {
	answerFolderQuestion,
	folderTrustNames,
	trustedOutcome,
	waitingSchedules,
} from "./folderQuestions";

const ipc = vi.hoisted(() => ({
	give: vi.fn(async (_question: unknown, _replace: boolean) => undefined),
	settle: vi.fn(
		async (
			{ operationId }: { operationId: string },
			_outcome: string,
		): Promise<Record<string, unknown>> => ({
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

	it("reads a delegated worker's receipt by its status", () => {
		expect(trustedOutcome([{ status: "active" }])).toEqual({ kind: "started", agentIds: [] });
		expect(trustedOutcome([{ status: "starting" }])).toEqual({ kind: "still_untrusted" });
		expect(trustedOutcome([{ status: "start_failed" }])).toEqual({ kind: "failed" });
	});

	it("trusts the folder before the start goes on", async () => {
		const own = question();
		await expect(answerFolderQuestion(own, true, [own])).resolves.toEqual({
			kind: "started",
			agentIds: ["agent-of-start-1"],
		});
		expect(ipc.give).toHaveBeenCalledWith(own, false);
		expect(ipc.give.mock.invocationCallOrder[0]).toBeLessThan(
			ipc.settle.mock.invocationCallOrder[0] ?? 0,
		);
	});

	it("ends only that start on Don't trust, and trusts nothing", async () => {
		const own = question();
		await expect(
			answerFolderQuestion(own, false, [own, question({ operationId: "start-2" })]),
		).resolves.toEqual({ kind: "ended" });
		expect(ipc.settle.mock.calls).toEqual([[own, "end"]]);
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
			question({ operationId: "start-5", server: "build-box" }),
		]);
		expect(ipc.settle.mock.calls).toEqual([
			[own, "go_on"],
			[same, "go_on"],
		]);
	});

	it("has a server ask again about a folder that changed since", async () => {
		ipc.give.mockRejectedValueOnce({ code: "folder_trust_folder_changed", message: "changed" });
		ipc.settle.mockResolvedValueOnce({
			state: "retry_required",
			recovery: { error_code: "agent_spawn_waiting_for_folder_trust" },
		});
		const own = question({ server: "build-box" });
		await expect(answerFolderQuestion(own, true, [own])).resolves.toEqual({
			kind: "folder_changed",
		});
		expect(ipc.settle.mock.calls).toEqual([[own, "go_on"]]);
	});

	it("says the agent started where the provider trusts the changed folder already", async () => {
		ipc.give.mockRejectedValueOnce({ code: "folder_trust_folder_changed", message: "changed" });
		const own = question({ server: "build-box" });
		await expect(answerFolderQuestion(own, true, [own])).resolves.toEqual({
			kind: "started",
			agentIds: ["agent-of-start-1"],
		});
		ipc.give.mockRejectedValueOnce({ code: "folder_trust_folder_changed", message: "changed" });
		ipc.settle.mockResolvedValueOnce({ state: "prompt_delivery_uncertain" });
		await expect(answerFolderQuestion(own, true, [own])).resolves.toEqual({
			kind: "started",
			agentIds: [],
		});
	});

	it("leaves the start waiting where the server goes by another app, until the person replaces it", async () => {
		ipc.give.mockRejectedValueOnce({ code: "folder_trust_other_app", message: "other" });
		const own = question({ server: "build-box" });
		await expect(answerFolderQuestion(own, true, [own])).resolves.toEqual({ kind: "other_app" });
		expect(ipc.settle).not.toHaveBeenCalled();
		await answerFolderQuestion(own, true, [own], true);
		expect(ipc.give).toHaveBeenLastCalledWith(own, true);
	});

	it("tells a folder that is still untrusted from a start that failed", async () => {
		const own = question();
		ipc.settle.mockResolvedValueOnce({
			state: "retry_required",
			recovery: { error_code: "agent_spawn_waiting_for_folder_trust" },
		});
		await expect(answerFolderQuestion(own, true, [own])).resolves.toEqual({
			kind: "still_untrusted",
		});
		ipc.settle.mockResolvedValueOnce({ state: "failed" });
		await expect(answerFolderQuestion(own, true, [own])).resolves.toEqual({ kind: "failed" });
	});
});

describe("what the card names", () => {
	it("names an account as the person did, and by its folder where the app lists none", () => {
		const accounts = [
			{ id: "1", provider: "antigravity" as const, name: "Work", dir: "/dure/accounts/agy-1" },
		];
		expect(folderTrustNames({ provider: "antigravity", account: "agy-1" }, accounts).account).toBe(
			"Work",
		);
		expect(folderTrustNames({ provider: "antigravity", account: "agy-2" }, accounts).account).toBe(
			"agy-2",
		);
		expect(
			folderTrustNames({ provider: "antigravity", account: null }, accounts).account,
		).toBeUndefined();
	});
});
