import { describe, expect, it, vi } from "vitest";
import {
	readWorkClaimProgress,
	readWorkClaims,
	workClaimUnsupported,
} from "@/lib/ipc/dureWorkClaims";
import { agentRuntimeBackendEnvelope } from "@/test/dureAgentRuntimeFixtures";

const envelope = agentRuntimeBackendEnvelope();
const profileId = envelope.routeAuthority.profileId;
const answering = (result: unknown) =>
	vi.fn().mockResolvedValue({ ...envelope, result });

describe("readWorkClaimProgress", () => {
	it("asks once for every repository and tolerates new states and evidence", async () => {
		const item = {
			repository: "/repo/.git", issue: "5212", lead: "lead", owner: null,
			state: "future", claimedAtMs: 123,
			evidence: [{ kind: "future" }, { kind: "claim", agentId: "lead" }],
		};
		const backend = answering({ schemaVersion: 1, complete: false, items: [item] });
		const { items } = await readWorkClaimProgress(profileId, backend);
		expect(backend.mock.calls[0][1].operation).toBe("work_claim.progress");
		expect(backend.mock.calls[0][1].body).toEqual({ schemaVersion: 1 });
		expect(items).toEqual([{ ...item, state: "unknown", evidence: [item.evidence[1]] }]);
	});

	it("rejects a malformed snapshot instead of treating it as a release", async () => {
		await expect(readWorkClaimProgress(profileId, answering({
			schemaVersion: 1, complete: true, items: [{ state: "no_worker" }],
		}))).rejects.toMatchObject({ code: "work_claim_response_invalid" });
	});
});

describe("readWorkClaims", () => {
	it("reads and normalizes work_claim.list responses", async () => {
		const backend = answering({
			schemaVersion: 1,
			complete: true,
			claims: [
				{
					schemaVersion: 1,
					agentId: "agent-chat",
					claimedAtMs: 1000,
					updatedAtMs: 2000,
					claim: {
						repository: "/work/dure/.git",
						holder: "login-fix",
						sessionId: "session-1",
						workspaceId: null,
						issue: "2651",
						branch: "agent/login-fix",
						worktree: "/work/dure/.worktrees/login-fix",
						paths: ["src/components/work/**"],
						note: "Right side panel",
					},
				},
			],
		});

		const listed = await readWorkClaims(profileId, undefined, backend);
		expect(backend.mock.calls[0][1]).toMatchObject({
			operation: "work_claim.list",
			body: { schemaVersion: 1 },
		});
		expect(listed).toEqual({
			complete: true,
			claims: [
				{
					schemaVersion: 1,
					claimedAtMs: 1000,
					updatedAtMs: 2000,
					claim: {
						repository: "/work/dure/.git",
						holder: "login-fix",
						sessionId: "session-1",
						issue: "2651",
						branch: "agent/login-fix",
						worktree: "/work/dure/.worktrees/login-fix",
						paths: ["src/components/work/**"],
						note: "Right side panel",
					},
				},
			],
		});
	});

	it("rejects malformed claim records", async () => {
		const backend = answering({
			schemaVersion: 1,
			complete: true,
			claims: [{ schemaVersion: 1, claim: { holder: "bad" } }],
		});
		await expect(readWorkClaims(profileId, undefined, backend)).rejects.toMatchObject({
			code: "work_claim_response_invalid",
		});
	});

	it("recognizes backends that predate work_claim.v1", async () => {
		const missing = await readWorkClaims(
			profileId,
			undefined,
			vi.fn().mockRejectedValue({
				code: "backend_transport_capability_missing",
				message: "missing",
				details: { capability: "work_claim.v1" },
			}),
		).catch((error: unknown) => error);
		expect(workClaimUnsupported(missing)).toBe(true);
		expect(workClaimUnsupported(new Error("other"))).toBe(false);
	});
});
