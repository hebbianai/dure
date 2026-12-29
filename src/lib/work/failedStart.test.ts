import { describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import type { createRunRequester } from "@/lib/ipc/dureAgentRun";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { confirmStartLogin, type FailedStart, readStart, removeStart, retryStart, undelivered } from "@/lib/work/failedStart";

type Request = ReturnType<typeof createRunRequester>;
const backend = { id: "dure-local", generation: "local-v1" };
const authority = { profileId: "local", target: { source: "local", hostId: "local" }, backend } as unknown as FailedStart["authority"];
const NOW = 10_000_000;
const failed = { kind: "retry_required", stage: "structured_launch", error_code: "host_failed", error_detail: "the evidence" };

function receipt(patch: Record<string, unknown> = {}) {
	return {
		schemaVersion: 1,
		operationId: "start-a",
		state: "retry_required",
		lastSequence: 4,
		completed: [{ stage: "worktree" }],
		recovery: failed,
		terminalCode: null,
		createdAtMs: 1,
		updatedAtMs: 1,
		plan: {
			agentId: "agent-a",
			planToken: "plan-a",
			request: { agentName: "review", providerId: "claude", worktree: { kind: "dedicated", branch: "agent/review" } },
		},
		...patch,
	};
}

/** A backend that answers each operation with its result. */
const answering = (results: Record<string, unknown>) =>
	vi.fn(async (operation: string) => ({ backend, routeAuthority: authority, result: results[operation] })) as unknown as Request &
		ReturnType<typeof vi.fn>;

const reading = (patch?: Record<string, unknown>) =>
	readStart("local", "agent-a", {
		nowMs: NOW,
		request: answering({
			"agent_spawn.list": { runs: [{ agentId: "agent-a", operationId: "start-a" }] },
			"agent_spawn.status": { schemaVersion: 1, receipt: receipt(patch), conversation: { conversation: "dm-a", seq: 1 } },
		}),
	});

const start: FailedStart = {
	agentId: "agent-a", name: "review", operationId: "start-a", authority, planToken: "plan-a", lastSequence: 4,
	note: { conversation: "dm-a", seq: 1 },
};

describe("a start that failed (#3532)", () => {
	it("can sign in for a child with no personal message but cannot retry its order", async () => {
		const request = {
			providerId: "codex", agentName: "review", executionProfile: { kind: "provider_default" },
			parentAgent: { agentId: "lead" }, promptDigest: "sha256:digest",
		};
		const read = answering({
			"agent_spawn.list": { runs: [{ agentId: "agent-a", operationId: "start-a" }] },
			"agent_spawn.status": { schemaVersion: 1, conversation: null, receipt: receipt({
				plan: { ...receipt().plan, request },
				recovery: { ...failed, error_code: "codex_app_server_credential_unavailable" },
			}) },
		});
		const result = await readStart("local", "agent-a", { request: read });
		expect(result).toMatchObject({ is: "failed", start: { onlyRemove: true, login: { provider: "codex" } } });
		expect(result).toHaveProperty("updatedAtMs", 1);
		if (result.is === "failed") await confirmStartLogin(result.start, read);
	});

	it("checks only the original operation and refuses a login after its Run succeeded", async () => {
		const request = { agentName: "review", providerId: "codex", executionProfile: { kind: "provider_default" } };
		const loginStart = { ...start, login: { provider: "codex" as const } };
		const status = (patch: Record<string, unknown>) => answering({
			"agent_spawn.status": { schemaVersion: 1, receipt: receipt({
				plan: { ...receipt().plan, request },
				recovery: { ...failed, error_code: "codex_app_server_credential_unavailable" },
				...patch,
			}) },
		});
		const check = status({});
		await confirmStartLogin(loginStart, check);
		expect(check).toHaveBeenCalledExactlyOnceWith(
			"agent_spawn.status", { schemaVersion: 1, operationId: "start-a", includeStart: true }, { kind: "exact", authority },
		);
		await expect(confirmStartLogin(loginStart, status({ state: "succeeded", recovery: { kind: "none" } }))).rejects.toThrow();
		await expect(confirmStartLogin(loginStart, status({ operationId: "other" }))).rejects.toThrow();
	});

	it("targets only an explicit login in a recoverable launch receipt", async () => {
		const login = async (executionProfile: unknown, worktree = { kind: "dedicated" }) => {
			const request = { providerId: "codex", agentName: "review", executionProfile, worktree };
			const result = await reading({
				plan: { ...receipt().plan, request },
				recovery: { ...failed, error_code: "codex_app_server_credential_unavailable" },
			});
			return result.is === "failed" ? result.start.login : undefined;
		};
		expect(await login({ kind: "provider_default" })).toEqual({ provider: "codex" });
		expect(await login({ kind: "credential_reference", reference_id: "codex-team", credential_generation: null }))
			.toEqual({ provider: "codex", referenceId: "codex-team" });
		expect(await login(undefined)).toBeUndefined();
		expect(await login({ kind: "credential_reference" })).toBeUndefined();
		expect(await login({ kind: "provider_default" }, { kind: "cloud" })).toBeUndefined();
	});

	it("reads the failed step and what another try needs", async () => {
		expect(await reading()).toEqual({
			is: "failed",
			updatedAtMs: 1,
			start: {
				...start,
				step: {
					stage: "structured_launch", errorCode: "host_failed", detail: "the evidence",
					providerId: "claude", branch: "agent/review", sameAccount: true,
				},
			},
		});
	});

	it.each([
		["applying", "continue"],
		["inspect_before_retry", "inspect_before_retry"],
	])("reads one that stays %s as starting, and as cut off once it recorded nothing for long", async (state, kind) => {
		const cut = { state, recovery: { kind } };
		expect(await reading({ ...cut, updatedAtMs: NOW - 60_000 })).toEqual({ is: "starting" });
		expect(await reading({ ...cut, updatedAtMs: 1 })).toEqual({ is: "failed", updatedAtMs: 1, start });
	});

	it.each([
		["its first message didn't reach the running agent", { recovery: { ...failed, stage: "prompt_delivery" } }],
		["it was cut off after its launch", { state: "applying", recovery: { kind: "continue" }, completed: [{ stage: "runtime_launch" }] }],
		["it succeeded", { state: "succeeded", recovery: { kind: "none" } }],
		["its Run ended another way", { state: "failed", recovery: { kind: "none" }, terminalCode: "launch_refused" }],
	])("is no failed start when %s", async (_why, patch) => {
		expect(await reading(patch)).toEqual({ is: "other" });
	});

	it("waits, however long, for the person to trust its folder (#3460)", async () => {
		const waits = { ...failed, stage: "runtime_launch", error_code: "agent_spawn_waiting_for_folder_trust" };
		expect(await reading({ recovery: waits, updatedAtMs: 1 })).toEqual({ is: "waits", name: start.name, updatedAtMs: 1 });
	});

	it.each(["agent_spawn_discarded", "agent_spawn_folder_not_trusted"])("leaves only Remove once its Run ended with %s", async (terminalCode) => {
		const ended = { state: "failed", recovery: { kind: "none" }, terminalCode };
		const why = terminalCode === "agent_spawn_folder_not_trusted" ? { folderDeclined: true, startFailedAtMs: 1 } : {};
		expect(await reading(ended)).toEqual({ is: "failed", updatedAtMs: 1, start: { ...start, onlyRemove: true, ...why } });
	});

	it("leaves only Remove when its first words are kept nowhere", async () => {
		const plan = { ...receipt().plan, request: { ...receipt().plan.request, promptDigest: `sha256:${"c".repeat(64)}` } };
		const read = (conversation?: unknown) =>
			readStart("local", "agent-a", {
				nowMs: NOW,
				request: answering({
					"agent_spawn.list": { runs: [{ agentId: "agent-a", operationId: "start-a" }] },
					"agent_spawn.status": { schemaVersion: 1, receipt: receipt({ plan }), conversation },
				}),
			});
		expect(await read()).toMatchObject({ is: "failed", start: { onlyRemove: true } });
		expect(await read({ conversation: "dm-a", seq: 1 })).not.toMatchObject({ start: { onlyRemove: true } });
	});

	it("goes on with the same Run and its first message", async () => {
		const request = answering({ "agent_spawn.apply": {} });
		await retryStart("local", start, { request, readNote: async () => "Review it" });
		expect(request).toHaveBeenCalledExactlyOnceWith(
			"agent_spawn.apply",
			{ schemaVersion: 1, operationId: "start-a", planToken: "plan-a", expectedLastSequence: 4, prompt: "Review it" },
			{ kind: "exact", authority },
		);
	});

	it("starts nothing when the first message can't be read", async () => {
		const request = answering({});
		await expect(retryStart("local", start, { request, readNote: async () => { throw new Error("unread"); } })).rejects.toThrow("unread");
		expect(request).not.toHaveBeenCalled();
	});

	it("says the person's messages wait, or nothing once no try is left, and leaves the others", () => {
		const messages = [{ author: "me", receipt: "sent" }, { author: "other" }] as unknown as Parameters<typeof undelivered>[0];
		const said = (only: Pick<FailedStart, "onlyRemove">) =>
			undelivered(messages, "me" as Parameters<typeof undelivered>[1], only).map(({ receipt }) => receipt);
		expect(said({})).toEqual(["waits", undefined]);
		expect(said({ onlyRemove: true })).toEqual(["none", undefined]);
	});

	it("removes by ending the Run, and only a Run that ended counts", async () => {
		const request = answering({ "agent_spawn.discard": { receipt: receipt({ state: "failed" }) } });
		await removeStart(start, { request });
		expect(request).toHaveBeenCalledExactlyOnceWith(
			"agent_spawn.discard", { schemaVersion: 1, operationId: "start-a" }, { kind: "exact", authority },
		);
		await expect(removeStart(start, { request: answering({ "agent_spawn.discard": { receipt: receipt() } }) })).rejects.toThrow();
	});

	it.each([
		["agent_spawn_discard_runtime_present", undefined, "work.failedStart.hasSession"],
		["agent_spawn_discard_runtime_unreadable", undefined, "work.failedStart.unreadable"],
		["backend_transport_capability_missing", { capability: "agent_spawn.discard.v1" }, "work.failedStart.updateBackend"],
	])("says what to do when the backend answers %s", async (code, details, key) => {
		const request = vi.fn(async () => {
			throw new DureBackendRequestError(code, "english", { kind: "contract" }, details);
		}) as unknown as Request;
		await expect(removeStart(start, { request })).rejects.toThrow(t(key));
	});
});

it("keeps only removal for a failed start after shutdown", async () => {
	const request = { agentName: "old", providerId: "codebuff", executionProfile: { kind: "provider_default" } };
	const result = await reading({
		plan: { ...receipt().plan, request },
		recovery: { ...failed, error_code: "codex_app_server_credential_unavailable" },
	});
	expect(result).toMatchObject({ is: "failed", start: { onlyRemove: true, step: { reasonCode: "provider_service_ended" } } });
	if (result.is === "failed") expect(result.start.login).toBeUndefined();
});
