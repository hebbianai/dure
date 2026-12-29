import { beforeEach, describe, expect, it, vi } from "vitest";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { chosenCheckout } from "./newAgentCheckout";
import {
	keepNewAgentAttempt,
	readNewAgentAttempt,
	forgetNewAgentAttempt,
	type NewAgentAttempt,
} from "./newAgentAttempt";

const attempt = (): NewAgentAttempt => ({
	schemaVersion: 1,
	request: {
		requestId: "request-one",
		body: "Keep these words",
		files: [
			{
				fileName: "note.txt",
				mediaType: "text/plain",
				bytes: 1,
				dataB64: "YQ==",
			},
		],
		projectId: null,
		hostId: null,
		provider: "codex",
		accountId: null,
		model: null,
		effort: null,
		permission: "inherit",
		name: null,
		reportsTo: null,
	},
	prepared: {
		route: testDureBackendRouteAuthority("backend-one", "generation-one"),
		body: {
			schemaVersion: 1,
			idempotencyKey: "request-one",
			note: "Keep these words",
			attachments: ["/saved/note.txt"],
			place: { kind: "no_project" },
			providerId: "codex",
		},
	},
	uncertain: true,
});
beforeEach(() => localStorage.clear());

describe("an unsettled New request across reloads", () => {
	it("keeps its note, file references, route and uncertainty before the call, without copying file bytes", async () => {
		const pending = attempt();
		await keepNewAgentAttempt(pending);
		expect(readNewAgentAttempt()).toEqual({
			...pending,
			request: {
				...pending.request,
				files: [{ fileName: "note.txt", mediaType: "text/plain", bytes: 1 }],
			},
		});
		await forgetNewAgentAttempt("a-different-request");
		expect(readNewAgentAttempt()).not.toBeNull();
		await forgetNewAgentAttempt(pending.request.requestId);
		expect(readNewAgentAttempt()).toBeNull();
	});
	it("reads a start kept by an earlier version in the project's own checkout", async () => {
		const pending = attempt();
		await keepNewAgentAttempt({
			...pending,
			request: { ...pending.request, projectId: "cedar", useWorktree: false },
		} as NewAgentAttempt);
		expect(chosenCheckout(readNewAgentAttempt()!.request)).toEqual({ kind: "own" });
	});
	it("rejects an invalid second-start marker without forgetting the stored attempt", async () => {
		await keepNewAgentAttempt({ ...attempt(), afterRefusal: true });
		expect(readNewAgentAttempt()?.afterRefusal).toBe(true);
		const saved = readNewAgentAttempt();
		for (const afterRefusal of [false, null, "true", 1]) {
			const stored = JSON.stringify({ ...saved, afterRefusal });
			expect(() => readNewAgentAttempt({ getItem: () => stored, setItem: vi.fn(), removeItem: vi.fn() })).toThrow();
		}
	});

	it("does not replace another window's unsettled request", async () => {
		await keepNewAgentAttempt(attempt());
		await expect(
			keepNewAgentAttempt({
				...attempt(),
				request: { ...attempt().request, requestId: "another-window" },
			}),
		).rejects.toThrow();
		expect(readNewAgentAttempt()?.request.requestId).toBe("request-one");
	});
	it("keeps malformed recovery data and refuses a new key instead of silently forgetting it", async () => {
		const storage = {
			getItem: () => "{unreadable",
			setItem: () => {
				throw new Error("Must not replace it");
			},
			removeItem: () => {
				throw new Error("Must not remove it");
			},
		};
		expect(() => readNewAgentAttempt(storage)).toThrow();
		await expect(keepNewAgentAttempt(attempt(), storage)).rejects.toThrow();
	});
});
