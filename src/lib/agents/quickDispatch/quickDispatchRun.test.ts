import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import type { Project } from "@/types";
import { supportsCanonicalAddAgentRun } from "@/lib/agents/addAgentCanonicalRun";
import { quickDispatchAgentId } from "@/lib/agents/quickDispatch/quickDispatchRemote";
import type { QuickDispatchIntentV1 } from "@/lib/agents/quickDispatch/quickDispatchIntent";
import { MAX_QUICK_DISPATCH_PROMPT_BYTES } from "@/lib/agents/quickDispatch/quickDispatchPrompt";
import type { QuickDispatchRunDependencies } from "@/lib/agents/quickDispatch/quickDispatchRun";
import {
	followQuickDispatchIntents,
	runQuickDispatch,
} from "@/lib/agents/quickDispatch/quickDispatchRun";

const project = {
	id: "p1",
	name: "P",
	path: "/repo/p",
	kind: "local" as const,
	isRepo: true,
};
const baseSha = "a".repeat(40);
const codexWork = {
	id: "acc-codex-work",
	provider: "codex" as const,
	name: "Codex work",
	dir: "/accounts/codex-work",
};
const intent = {
	schemaVersion: 1 as const,
	intentId: "qd_1",
	createdAtMs: 0,
	promptText: "Fix the sidebar flicker",
	attachmentPaths: ["/att/1.png"],
	projectId: "p1",
	providerId: "claude" as const,
	model: "opus",
	effort: "xhigh",
	typedName: null,
	state: "pending" as const,
};

function makeDeps() {
	/** What a backend runs: the policy a prepared Run was made from. */
	const runCanonical = vi.fn().mockResolvedValue({});
	return {
		inTurn: (_intentId: string, work: () => Promise<void>) => work(),
		pending: (one: QuickDispatchIntentV1): QuickDispatchIntentV1 | undefined => one,
		watchDownload: vi.fn(() => vi.fn()),
		// Typed so a test can reassign it with real accounts or uiPrefs.
		readState: (): ReturnType<QuickDispatchRunDependencies["readState"]> => ({
			projects: [project],
			agents: [],
			accounts: [],
		}),
		suggestName: vi.fn().mockResolvedValue("fix-sidebar-flicker"),
		deterministicName: vi.fn().mockReturnValue("fix-sidebar-flicker"),
		readRepoBranchState: vi
			.fn<QuickDispatchRunDependencies["readRepoBranchState"]>()
			.mockResolvedValue({ branches: [], worktrees: [] }),
		suggestDisplayName: vi.fn(),
		resolveBaseRef: vi.fn().mockResolvedValue("origin/main"),
		resolveBaseRefSha: vi
			.fn<QuickDispatchRunDependencies["resolveBaseRefSha"]>()
			.mockResolvedValue(baseSha),
		pin: vi.fn((_intentId, resolution) => resolution),
		probeSetup: vi.fn().mockResolvedValue("pnpm install"),
		resolvePaneTarget: vi.fn(() => ({
			spaceId: "space-1",
			windowLabel: "main",
		})),
		prepareCanonical: vi.fn(async (input: unknown) => ({ input }) as { input: unknown } | null),
		runCanonical,
		runPreparedCanonical: (prepared: { input: unknown }, paneTarget: unknown) =>
			runCanonical(prepared.input, paneTarget),
		claimStart: vi.fn((_intentId: string, starter: "backend" | "app") => starter),
		runRemote: vi.fn().mockResolvedValue({ id: "remote-agent" }),
		complete: vi.fn(),
		fail: vi.fn(),
		nowMs: () => 42,
		delay: vi.fn().mockResolvedValue(undefined),
	};
}

/** The journal's two ends of a start: the agent is there, or it failed. */
function outcome(deps: { complete: ReturnType<typeof vi.fn>; fail: ReturnType<typeof vi.fn> }) {
	return { done: deps.complete.mock.calls.length, failed: deps.fail.mock.calls.length };
}

describe("runQuickDispatch", () => {
	it.each([false, true])("launches in the selected checkout without Git or setup probes (repository=%s)", async (isRepo) => {
		const deps = makeDeps();
		deps.readState = () => ({ projects: [{ ...project, isRepo }], agents: [], accounts: [] });
		deps.readRepoBranchState.mockRejectedValue(new Error("must not inspect branches"));
		deps.resolveBaseRef.mockRejectedValue(new Error("must not resolve a base"));
		deps.probeSetup.mockRejectedValue(new Error("must not run setup"));
		await runQuickDispatch({ ...intent, useWorktree: false }, deps as never);
		expect(deps.fail).not.toHaveBeenCalled();
		expect(deps.runCanonical).toHaveBeenCalledWith(expect.objectContaining({
			project: expect.objectContaining({ path: project.path }),
			useWorktree: false, setupCommand: null,
		}), expect.anything());
		expect(deps.runCanonical.mock.calls[0][0]).not.toHaveProperty("worktreePlan");
		expect(deps.readRepoBranchState).not.toHaveBeenCalled();
		expect(deps.resolveBaseRef).not.toHaveBeenCalled();
		expect(deps.resolveBaseRefSha).not.toHaveBeenCalled();
		expect(deps.probeSetup).not.toHaveBeenCalled();
		expect(deps.pin).toHaveBeenCalledWith(intent.intentId, {
			resolvedName: "fix-sidebar-flicker", resolvedBaseSha: null, resolvedSetupCommand: null,
		});
	});

	it.each([undefined, true])("preserves worktree launch for legacy and opted-in intents (%s)", async (useWorktree) => {
		const deps = makeDeps();
		await runQuickDispatch({ ...intent, useWorktree }, deps as never);
		expect(deps.runCanonical).toHaveBeenCalledWith(expect.objectContaining({
			useWorktree: true, worktreePlan: expect.objectContaining({ baseRef: baseSha, action: "create-new-branch" }),
		}), expect.anything());
	});

	it.each(["require_approvals", "auto_edit", "bypass_approvals"] as const)("replays exact %s permission and disabled setup through the canonical run", async (permissionOverride) => {
		const deps = makeDeps();
		await runQuickDispatch({
			...intent, permissionOverride, runSetup: false,
		} as QuickDispatchIntentV1, deps as never);
		expect(deps.runCanonical).toHaveBeenCalledWith(expect.objectContaining({
			permissionOverride, setupCommand: null,
		}), expect.anything());
		expect(deps.probeSetup).not.toHaveBeenCalled();
		expect(deps.pin).toHaveBeenCalledWith(intent.intentId, expect.objectContaining({ resolvedSetupCommand: null }));
	});

	it("skips the naming stage when the name is already settled", async () => {
		const deps = makeDeps();
		await runQuickDispatch({ ...intent, typedName: "fix-x" }, deps as never);
		expect(outcome(deps)).toEqual({ done: 1, failed: 0 });
		expect(deps.readRepoBranchState).not.toHaveBeenCalled();
	});

	it("treats branches and worktrees the repository still holds as taken names", async () => {
		const deps = makeDeps();
		deps.readState = () => ({
			projects: [project],
			agents: [{ id: "a1", projectId: "p1", name: "fix" } as never],
			accounts: [],
		});
		deps.readRepoBranchState.mockResolvedValue({
			branches: [
				{ name: "main" },
				{ name: "agent/fix-2", checkedOutAt: "/repo/p/.worktrees/fix-2" },
				{ name: "agent/fix-3" },
			],
			worktrees: [
				{ path: "/repo/p", branch: "main", isMain: true },
				{ path: "/repo/p/.worktrees/fix-2", branch: "agent/fix-2", isMain: false },
				{ path: "/repo/p/.worktrees/fix-4", branch: "codex/other", isMain: false },
			],
		});
		await runQuickDispatch(intent, deps as never);
		expect(deps.readRepoBranchState).toHaveBeenCalledWith(project);
		const takenNames = ["fix", "fix-2", "fix-3", "fix-4"];
		expect(deps.deterministicName).toHaveBeenCalledWith(
			expect.objectContaining({ takenNames }),
		);
		expect(deps.suggestName).toHaveBeenCalledWith(
			expect.objectContaining({ takenNames }),
		);
	});

	it("journals a failure when the canonical run rejects", async () => {
		const deps = makeDeps();
		deps.runCanonical.mockRejectedValue(new Error("boom"));
		await runQuickDispatch(intent, deps as never);
		expect(outcome(deps)).toEqual({ done: 0, failed: 1 });
	});

	it("spawns without waiting for the AI name suggestion", async () => {
		// Red on the awaited tree: the LLM naming call (2-6s through a cold
		// provider CLI) ran to completion before the spawn even started.
		const deps = makeDeps();
		deps.suggestName.mockReturnValue(new Promise<string>(() => {}));
		await runQuickDispatch(intent, deps as never);
		expect(deps.deterministicName).toHaveBeenCalledTimes(1);
		expect(deps.runCanonical).toHaveBeenCalledTimes(1);
		expect(deps.complete).toHaveBeenCalledWith("qd_1");
	});

	it("adopts the AI suggestion as the display name after the spawn", async () => {
		const deps = makeDeps();
		deps.suggestName.mockResolvedValue("prettier-name");
		deps.runCanonical.mockResolvedValue({
			run: { agentId: "agent-9" },
			disposition: "pane",
		});
		await runQuickDispatch(intent, deps as never);
		await new Promise((resolve) => setTimeout(resolve, 0));
		expect(deps.suggestDisplayName).toHaveBeenCalledWith(
			"agent-9",
			"prettier-name",
		);
	});

	it("launches a Korean prompt before naming completes and only renames its display title", async () => {
		const deps = makeDeps();
		deps.deterministicName.mockReturnValue("codex-1");
		let suggestName!: (name: string) => void;
		deps.suggestName.mockReturnValue(new Promise<string>((resolve) => {
			suggestName = resolve;
		}));
		deps.runCanonical.mockResolvedValue({
			run: { agentId: "agent-9" },
			disposition: "pane",
		});

		const run = runQuickDispatch(
			{
				...intent,
				providerId: "codex",
				promptText: "코드 구조 정리하고 재사용성 높이기",
			},
			deps as never,
		);
		try {
			await vi.waitFor(() => expect(deps.complete).toHaveBeenCalledWith("qd_1"));
			expect(deps.suggestDisplayName).not.toHaveBeenCalled();
		} finally {
			suggestName("provider-thread-title");
			await run;
		}
		await vi.waitFor(() => expect(deps.suggestDisplayName).toHaveBeenCalledWith(
			"agent-9", "provider-thread-title",
		));

		const call = deps.runCanonical.mock.calls[0]?.[0];
		expect(call.agentName).toBe("codex-1");
		expect(call.worktreePlan).toMatchObject({
			branch: "agent/codex-1",
			worktreePath: "/repo/p/.worktrees/codex-1",
		});
		expect(deps.pin).toHaveBeenCalledWith(intent.intentId, expect.objectContaining({
			resolvedName: "codex-1",
		}));
		expect(outcome(deps)).toEqual({ done: 1, failed: 0 });
	});

	it("keeps the deterministic fallback when non-ASCII naming fails", async () => {
		const deps = makeDeps();
		deps.deterministicName.mockReturnValue("codex-1");
		deps.suggestName.mockRejectedValue(new Error("naming unavailable"));

		await runQuickDispatch(
			{
				...intent,
				providerId: "codex",
				promptText: "코드 정리",
			},
			deps as never,
		);

		expect(deps.runCanonical).toHaveBeenCalledWith(
			expect.objectContaining({ agentName: "codex-1" }),
			expect.anything(),
		);
		expect(deps.complete).toHaveBeenCalledWith("qd_1");
		expect(deps.fail).not.toHaveBeenCalled();
	});

	it("never asks for a suggestion when the user typed the name", async () => {
		const deps = makeDeps();
		await runQuickDispatch({ ...intent, typedName: "fix-x" }, deps as never);
		expect(deps.suggestName).not.toHaveBeenCalled();
		expect(deps.suggestDisplayName).not.toHaveBeenCalled();
	});

	it("retries a same-intent failure a bounded number of times, then fails visibly", async () => {
		// Red on the silent-return tree: a permanently failing spawn left the
		// intent pending forever and the overlay row spinning for tens of
		// minutes (2026-08-31 claude host outage).
		const deps = makeDeps();
		deps.runCanonical.mockRejectedValue(
			Object.assign(new Error("structured_launch failed"), {
				code: "agent_run_stage_failed",
				details: {
					retry: "same_intent",
					errorCode: "claude_conversation_host_attach_failed",
				},
			}),
		);

		await runQuickDispatch(intent, deps as never);

		expect(deps.runCanonical).toHaveBeenCalledTimes(3);
		expect(deps.delay).toHaveBeenCalledTimes(2);
		expect(deps.complete).not.toHaveBeenCalled();
		expect(deps.fail).toHaveBeenCalledWith("qd_1", {
			code: "claude_conversation_host_attach_failed",
			message: "structured_launch failed",
			atMs: 42,
		});
		expect(outcome(deps)).toEqual({ done: 0, failed: 1 });
	});

	it("joins a run of the same dispatch that is still going", async () => {
		const deps = makeDeps();
		await Promise.all([
			runQuickDispatch(intent, deps as never),
			runQuickDispatch(intent, deps as never),
		]);
		expect(deps.runCanonical).toHaveBeenCalledOnce();
		expect(outcome(deps)).toEqual({ done: 1, failed: 0 });

		await runQuickDispatch(intent, deps as never);
		expect(deps.runCanonical).toHaveBeenCalledTimes(2);
	});

	it("recovers when a same-intent retry succeeds", async () => {
		const deps = makeDeps();
		deps.runCanonical
			.mockRejectedValueOnce(
				Object.assign(new Error("agent_run_outcome_unknown"), {
					details: { retry: "same_intent" },
				}),
			)
			.mockResolvedValueOnce({});

		await runQuickDispatch(intent, deps as never);

		expect(deps.runCanonical).toHaveBeenCalledTimes(2);
		expect(deps.fail).not.toHaveBeenCalled();
		expect(deps.complete).toHaveBeenCalledWith("qd_1");
		expect(outcome(deps)).toEqual({ done: 1, failed: 0 });
	});

	/** The backend's answer to a request whose start goes on past its time. */
	const goesOn = () =>
		Object.assign(new Error("backend request deadline exceeded"), {
			code: "backend_request_deadline_exceeded",
			details: { retry: "same_intent" },
		});

	it("follows a start that goes on, however often one request ends before it", async () => {
		const deps = makeDeps();
		for (let asked = 0; asked < 9; asked += 1) deps.runCanonical.mockRejectedValueOnce(goesOn());

		await runQuickDispatch(intent, deps as never);

		expect(deps.runCanonical).toHaveBeenCalledTimes(10);
		expect(outcome(deps)).toEqual({ done: 1, failed: 0 });
	});

	it("follows one whose plan takes long, too", async () => {
		const deps = makeDeps();
		deps.prepareCanonical.mockRejectedValueOnce(
			Object.assign(new Error("backend request deadline exceeded"), { code: "backend_request_deadline_exceeded" }),
		);
		await runQuickDispatch(intent, deps as never);
		expect(outcome(deps)).toEqual({ done: 1, failed: 0 });
	});

	it("follows a start of 35 minutes to its end", async () => {
		const deps = makeDeps();
		let minutes = 0;
		deps.nowMs = () => minutes * 60_000;
		deps.runCanonical.mockImplementation(async () => {
			minutes += 3;
			if (minutes < 35) throw goesOn();
			return {};
		});

		await runQuickDispatch(intent, deps as never);

		expect(outcome(deps)).toEqual({ done: 1, failed: 0 });
		expect(minutes).toBe(36);
	});

	it("ends a start that has gone on for 40 minutes, counted from the request", async () => {
		const deps = makeDeps();
		// The app was opened again in the meantime.
		let minutes = 36;
		deps.nowMs = () => minutes * 60_000;
		deps.runCanonical.mockImplementation(async () => {
			minutes += 3;
			throw goesOn();
		});

		await runQuickDispatch(intent, deps as never);

		expect(deps.runCanonical).toHaveBeenCalledTimes(2);
		expect(deps.fail).toHaveBeenCalledWith("qd_1", {
			code: "quick_dispatch_start_timed_out",
			message: t("agents.quickDispatch.startTimedOut", { minutes: 40 }),
			atMs: 42 * 60_000,
		});
		expect(outcome(deps)).toEqual({ done: 0, failed: 1 });
	});

	it("still bounds the failures of a start that went on in between", async () => {
		const deps = makeDeps();
		const lost = Object.assign(new Error("lost"), { details: { retry: "same_intent" } });
		for (const answer of [goesOn(), lost, goesOn(), lost, goesOn()]) deps.runCanonical.mockRejectedValueOnce(answer);
		deps.runCanonical.mockRejectedValue(lost);

		await runQuickDispatch(intent, deps as never);

		expect(deps.runCanonical).toHaveBeenCalledTimes(6);
		expect(outcome(deps)).toEqual({ done: 0, failed: 1 });
	});

	it("ends at once when this computer's backend didn't come back, and says so", async () => {
		const deps = makeDeps();
		deps.runCanonical.mockRejectedValue(
			Object.assign(new Error("Request failed."), {
				code: "agent_run_outcome_unknown",
				details: {
					retry: "same_intent",
					applyCode: "backend_transport_recovery_timeout",
					statusCode: "backend_transport_recovery_timeout",
				},
			}),
		);

		await runQuickDispatch(intent, deps as never);

		expect(deps.runCanonical).toHaveBeenCalledTimes(1);
		expect(deps.fail).toHaveBeenCalledWith(
			"qd_1",
			expect.objectContaining({ message: t("agents.quickDispatch.unreachableHere") }),
		);
	});

	it("says in numbers that there is no room for Claude's chat runtime", async () => {
		const deps = makeDeps();
		deps.runCanonical.mockRejectedValue(
			Object.assign(new Error("The agent could not start — the structured_launch step failed."), {
				code: "agent_run_stage_failed",
				details: {
					errorCode: "claude_conversation_runtime_no_room",
					detail: "Claude's chat runtime needs 308 MB in this host's home, and 205 MB is free.",
				},
			}),
		);

		await runQuickDispatch(intent, deps as never);

		expect(deps.fail).toHaveBeenCalledWith("qd_1", {
			code: "claude_conversation_runtime_no_room",
			message: t("agents.quickDispatch.claudeRoomHere", { needed: "308", free: "205" }),
			atMs: 42,
		});
	});

	it("passes the resolved pane target so the spawned agent's pane opens", async () => {
		const deps = makeDeps();
		await runQuickDispatch(intent, deps as never);
		expect(deps.runCanonical).toHaveBeenCalledWith(expect.anything(), {
			spaceId: "space-1",
			windowLabel: "main",
		});
	});

	it("passes a null pane target through when no space is resolvable", async () => {
		const deps = makeDeps();
		deps.resolvePaneTarget.mockReturnValue(null as never);
		await runQuickDispatch(intent, deps as never);
		expect(deps.runCanonical).toHaveBeenCalledWith(expect.anything(), null);
	});

	it("assembles a canonical background run from the intent", async () => {
		const deps = makeDeps();
		await runQuickDispatch(intent, deps as never);
		expect(deps.runCanonical).toHaveBeenCalledWith(
			expect.objectContaining({
				project,
				agentName: "fix-sidebar-flicker",
				provider: "claude",
				model: "opus",
				effort: "xhigh",
				accountId: null,
				actionId: "qd_1",
				useWorktree: true,
				worktreePlan: expect.objectContaining({
					branch: "agent/fix-sidebar-flicker",
					action: "create-new-branch",
					baseRef: baseSha,
				}),
				prompt: expect.stringContaining("/att/1.png"),
			}),
			expect.anything(),
		);
		expect(deps.complete).toHaveBeenCalledWith("qd_1");
		expect(deps.fail).not.toHaveBeenCalled();
	});

	/** Terminal launches retain their setup probe for all providers. */
	it("probes setup for a structured provider under the Terminal choice", async () => {
		const deps = makeDeps();
		deps.readState = () => ({ projects: [project], agents: [], accounts: [], uiPrefs: { defaultAgentPane: "terminal" } });
		await runQuickDispatch(intent, deps as never);
		const call = deps.runCanonical.mock.calls[0]?.[0];
		expect(deps.probeSetup).toHaveBeenCalled();
		expect(call.setupCommand).toContain("pnpm install");
	});

	it("a Terminal choice pins the PTY surface and probes setup like a native provider", async () => {
		const deps = makeDeps();
		deps.readState = () => ({
			projects: [project],
			agents: [],
			accounts: [],
			uiPrefs: { interfaceMode: "basic", defaultAgentPane: "terminal" },
		});
		await runQuickDispatch(intent, deps as never);
		const call = deps.runCanonical.mock.calls[0]?.[0];
		expect(call.interactionPreference).toBe("native_cli");
		expect(deps.probeSetup).toHaveBeenCalled();
		expect(call.setupCommand).toContain("pnpm install");
	});

	it.each([undefined, { interfaceMode: "basic" }, { interfaceMode: "pro" }, { interfaceMode: "basic", defaultAgentPane: "chat" }])(
		"leaves the Chat default unpinned with the existing Chat setup path (uiPrefs %o)",
		async (uiPrefs) => {
			const deps = makeDeps();
			deps.readState = () => ({ projects: [project], agents: [], accounts: [], ...(uiPrefs ? { uiPrefs } : {}) });
			await runQuickDispatch(intent, deps as never);
			expect(deps.runCanonical.mock.calls[0][0].interactionPreference).toBeUndefined();
			expect(deps.probeSetup).not.toHaveBeenCalled();
		},
	);

	it("keeps the probed setup command for a native-only provider", async () => {
		const deps = makeDeps();
		await runQuickDispatch({ ...intent, providerId: "kimi" }, deps as never);
		const call = deps.runCanonical.mock.calls[0]?.[0];
		expect(call.setupCommand).toContain("pnpm install");
		expect(call.setupCommand).toContain(".node-version");
	});

	it("assembles an input that satisfies supportsCanonicalAddAgentRun", async () => {
		const deps = makeDeps();
		await runQuickDispatch(intent, deps as never);
		const call = deps.runCanonical.mock.calls[0]?.[0];
		expect(supportsCanonicalAddAgentRun(call)).toBe(true);
	});

	it("resolves the journaled credential into the canonical spawn", async () => {
		const deps = makeDeps();
		deps.readState = () => ({
			projects: [project],
			agents: [],
			accounts: [codexWork],
		});
		await runQuickDispatch(
			{
				...intent,
				providerId: "codex",
				accountId: codexWork.id,
			},
			deps as never,
		);
		expect(deps.runCanonical).toHaveBeenCalledWith(
			expect.objectContaining({
				provider: "codex",
				accountId: codexWork.id,
				account: codexWork,
			}),
			expect.anything(),
		);
	});

	it("fails closed when the journaled credential is no longer available", async () => {
		const deps = makeDeps();
		deps.readState = () => ({ projects: [project], agents: [], accounts: [] });
		await runQuickDispatch(
			{
				...intent,
				providerId: "codex",
				accountId: codexWork.id,
			},
			deps as never,
		);
		expect(deps.runCanonical).not.toHaveBeenCalled();
		expect(deps.fail).toHaveBeenCalledWith(
			"qd_1",
			expect.objectContaining({
				code: "agent_launch_credential_unavailable",
			}),
		);
	});

	it("rejects a profile that the canonical backend cannot launch", async () => {
		const deps = makeDeps();
		const kimiAccount = {
			...codexWork,
			id: "acc-kimi-work",
			provider: "kimi" as const,
			name: "Kimi work",
		};
		deps.readState = () => ({
			projects: [project],
			agents: [],
			accounts: [kimiAccount],
		});
		await runQuickDispatch(
			{
				...intent,
				providerId: "kimi",
				accountId: kimiAccount.id,
			},
			deps as never,
		);
		expect(deps.suggestName).not.toHaveBeenCalled();
		expect(deps.runCanonical).not.toHaveBeenCalled();
		expect(deps.fail).toHaveBeenCalledWith(
			"qd_1",
			expect.objectContaining({
				code: "quick_dispatch_capability_unavailable",
			}),
		);
	});

	it("fails the intent when the project is gone", async () => {
		const deps = {
			...makeDeps(),
			readState: () => ({ projects: [], agents: [], accounts: [] }),
		};
		await runQuickDispatch(intent, deps as never);
		expect(deps.fail).toHaveBeenCalledWith(
			"qd_1",
			expect.objectContaining({ code: "quick_dispatch_project_unavailable" }),
		);
	});

	it("fails the intent when the assembled prompt exceeds the byte cap", async () => {
		const deps = makeDeps();
		await runQuickDispatch(
			{ ...intent, promptText: "x".repeat(17 * 1024) },
			deps as never,
		);
		expect(deps.fail).toHaveBeenCalledWith(
			"qd_1",
			expect.objectContaining({ code: "quick_dispatch_prompt_too_large" }),
		);
		expect(deps.runCanonical).not.toHaveBeenCalled();
	});

	it("fails on the byte cap when promptText alone fits but attachments push the assembled prompt over", async () => {
		const deps = makeDeps();
		// promptText alone is under the cap...
		const promptText = "x".repeat(16_350);
		expect(new TextEncoder().encode(promptText).length).toBeLessThan(
			MAX_QUICK_DISPATCH_PROMPT_BYTES,
		);
		// ...but the assembled prompt (promptText + one attachment reference
		// line) crosses it — this is the Task 9 handoff case: the cap check
		// must measure the ASSEMBLED prompt, not promptText alone.
		await runQuickDispatch({ ...intent, promptText }, deps as never);
		expect(deps.fail).toHaveBeenCalledWith(
			"qd_1",
			expect.objectContaining({ code: "quick_dispatch_prompt_too_large" }),
		);
		expect(deps.runCanonical).not.toHaveBeenCalled();
	});

	it("never rejects — canonical failure marks the intent failed", async () => {
		const deps = makeDeps();
		deps.runCanonical.mockRejectedValue(
			new Error("agent_spawn_idempotency_conflict"),
		);
		await expect(
			runQuickDispatch(intent, deps as never),
		).resolves.toBeUndefined();
		expect(deps.fail).toHaveBeenCalled();
	});

	it("never rejects even when journaling the failure itself throws", async () => {
		const deps = makeDeps();
		deps.runCanonical.mockRejectedValue(new Error("boom"));
		deps.fail.mockImplementation(() => {
			throw new Error("quick_dispatch_intent_storage_unavailable");
		});
		await expect(
			runQuickDispatch(intent, deps as never),
		).resolves.toBeUndefined();
	});

	// F2: journal the resolution pin before the destructive boundary so a
	// crash-resumed intent converges on the same immutable request instead of
	// re-deriving (and possibly double-spawning under) a different one.
	it("reuses a pinned name, base sha, and setup decision on resume", async () => {
		const deps = makeDeps();
		const pinnedSha = "a".repeat(40);
		await runQuickDispatch(
			{
				...intent,
				resolvedName: "already-named",
				resolvedBaseSha: pinnedSha,
				resolvedSetupCommand: null,
			},
			deps as never,
		);
		expect(deps.suggestName).not.toHaveBeenCalled();
		expect(deps.resolveBaseRef).not.toHaveBeenCalled();
		expect(deps.resolveBaseRefSha).not.toHaveBeenCalled();
		expect(deps.probeSetup).not.toHaveBeenCalled();
		expect(deps.pin).toHaveBeenCalledWith("qd_1", {
			resolvedName: "already-named",
			resolvedBaseSha: pinnedSha,
			resolvedSetupCommand: null,
		});
		const call = deps.runCanonical.mock.calls[0]?.[0];
		expect(call.agentName).toBe("already-named");
		expect(call.worktreePlan.baseRef).toBe(pinnedSha);
		expect(deps.complete).toHaveBeenCalledWith("qd_1");
	});

	it("pins the newly derived name and resolved base sha for a fresh dispatch", async () => {
		const deps = makeDeps();
		// The Terminal choice keeps the setup probe whose answer is pinned.
		deps.readState = () => ({ projects: [project], agents: [], accounts: [], uiPrefs: { defaultAgentPane: "terminal" } });
		const resolvedSha = "b".repeat(40);
		deps.resolveBaseRefSha.mockResolvedValue(resolvedSha);
		await runQuickDispatch(intent, deps as never);
		expect(deps.pin).toHaveBeenCalledWith("qd_1", {
			resolvedName: "fix-sidebar-flicker",
			resolvedBaseSha: resolvedSha,
			// The probe's answer is pinned as the shell-wrapped command the run
			// will execute, not the bare word it detected.
			resolvedSetupCommand: expect.stringContaining("pnpm install"),
		});
		const call = deps.runCanonical.mock.calls[0]?.[0];
		expect(call.worktreePlan.baseRef).toBe(resolvedSha);
	});

	it("falls back from a moving base ref to the exact HEAD commit", async () => {
		const deps = makeDeps();
		deps.readState = () => ({ projects: [project], agents: [], accounts: [], uiPrefs: { defaultAgentPane: "terminal" } });
		const headSha = "c".repeat(40);
		deps.resolveBaseRefSha.mockImplementation(
			async (_project: Project, ref: string) =>
				ref === "HEAD" ? headSha : undefined,
		);
		await runQuickDispatch(intent, deps as never);
		const call = deps.runCanonical.mock.calls[0]?.[0];
		expect(deps.resolveBaseRefSha.mock.calls.map(([, ref]) => ref)).toEqual([
			"origin/main",
			"HEAD",
		]);
		expect(call.worktreePlan.baseRef).toBe(headSha);
		expect(deps.pin).toHaveBeenCalledWith("qd_1", {
			resolvedName: "fix-sidebar-flicker",
			resolvedBaseSha: headSha,
			// The probe's answer is pinned as the shell-wrapped command the run
			// will execute, not the bare word it detected.
			resolvedSetupCommand: expect.stringContaining("pnpm install"),
		});
		expect(deps.fail).not.toHaveBeenCalled();
	});

	it("uses the first pinned resolution when another resume wins the race", async () => {
		const deps = makeDeps();
		const winningSha = "d".repeat(40);
		deps.pin.mockReturnValue({
			resolvedName: "winning-name",
			resolvedBaseSha: winningSha,
			resolvedSetupCommand: "echo winning-setup",
		});

		await runQuickDispatch(intent, deps as never);

		const call = deps.runCanonical.mock.calls[0]?.[0];
		expect(call.agentName).toBe("winning-name");
		expect(call.worktreePlan).toMatchObject({
			branch: "agent/winning-name",
			baseRef: winningSha,
		});
		expect(call.setupCommand).toBe("echo winning-setup");
	});

	it("does not spawn when neither the selected ref nor HEAD resolves exactly", async () => {
		const deps = makeDeps();
		deps.resolveBaseRefSha.mockResolvedValue(undefined);

		await runQuickDispatch(intent, deps as never);

		expect(deps.runCanonical).not.toHaveBeenCalled();
		expect(deps.fail).toHaveBeenCalledWith(
			"qd_1",
			expect.objectContaining({
				code: "quick_dispatch_base_commit_unavailable",
			}),
		);
	});

	it("does not spawn when the exact request cannot be pinned durably", async () => {
		const deps = makeDeps();
		deps.pin.mockImplementation(() => {
			throw new Error("quick_dispatch_intent_storage_unavailable");
		});
		await runQuickDispatch(intent, deps as never);
		expect(deps.runCanonical).not.toHaveBeenCalled();
		expect(deps.complete).not.toHaveBeenCalled();
		expect(deps.fail).toHaveBeenCalled();
	});

	it("does not auto-retry when prompt delivery is uncertain behind workspace trust", async () => {
		const deps = makeDeps();
		const uncertain = Object.assign(
			new Error(
				"The agent started, but it never confirmed the prompt (agent_spawn_prompt_behind_workspace_trust).",
			),
			{
				code: "agent_run_prompt_uncertain",
				details: { errorCode: "agent_spawn_prompt_behind_workspace_trust" },
			},
		);
		deps.runCanonical.mockRejectedValue(uncertain);
		await runQuickDispatch({ ...intent, useWorktree: false }, deps as never);
		expect(deps.runCanonical).toHaveBeenCalledTimes(1);
		expect(deps.delay).not.toHaveBeenCalled();
		expect(deps.fail).toHaveBeenCalledWith(
			intent.intentId,
			expect.objectContaining({
				code: "agent_spawn_prompt_behind_workspace_trust",
				doNotReplay: true,
			}),
		);
	});
});

describe("what a start downloads", () => {
	it("is asked for by one watch over all tries, which ends with the start", async () => {
		const deps = makeDeps();
		const unwatch = vi.fn();
		deps.watchDownload.mockReturnValue(unwatch);
		deps.runCanonical.mockRejectedValueOnce(
			Object.assign(new Error("backend request deadline exceeded"), { code: "backend_request_deadline_exceeded" }),
		);
		deps.runCanonical.mockImplementationOnce(async () => {
			expect(unwatch).not.toHaveBeenCalled();
			return {};
		});

		await runQuickDispatch(intent, deps as never);

		expect(deps.runCanonical).toHaveBeenCalledTimes(2);
		expect(deps.watchDownload).toHaveBeenCalledTimes(1);
		expect(deps.watchDownload.mock.calls[0]).toContain(intent.intentId);
		expect(unwatch).toHaveBeenCalledTimes(1);
	});

	it("is asked for a Claude Chat alone", async () => {
		const another = makeDeps();
		await runQuickDispatch({ ...intent, providerId: "codex" }, another as never);
		const inTerminal = makeDeps();
		inTerminal.readState = () =>
			({ projects: [project], agents: [], accounts: [], uiPrefs: { defaultAgentPane: "terminal" } }) as never;
		await runQuickDispatch(intent, inTerminal as never);

		for (const deps of [another, inTerminal]) {
			expect(outcome(deps)).toEqual({ done: 1, failed: 0 });
			expect(deps.watchDownload).not.toHaveBeenCalled();
		}
	});
});

describe("one window runs a start at a time", () => {
	/** Turns as two windows share them. */
	function sharedTurns() {
		let last = Promise.resolve();
		return (_intentId: string, work: () => Promise<void>) => {
			last = last.then(work, work);
			return last;
		};
	}

	it("a start that another window brought to its end isn't run again", async () => {
		const deps = makeDeps();
		deps.pending = () => undefined;

		await runQuickDispatch(intent, deps as never);

		expect(deps.runCanonical).not.toHaveBeenCalled();
		expect(outcome(deps)).toEqual({ done: 0, failed: 0 });
	});

	it("goes on with what the journal has by its turn", async () => {
		const deps = makeDeps();
		deps.pending = (one) => ({ ...one, resolvedName: "from-the-other-window" });

		await runQuickDispatch(intent, deps as never);

		expect(deps.runCanonical).toHaveBeenCalledWith(
			expect.objectContaining({ agentName: "from-the-other-window" }),
			expect.anything(),
		);
	});

	it("waits for its turn", async () => {
		const turns = sharedTurns();
		const order: string[] = [];
		let end!: () => void;
		const other = turns("qd_1", () => new Promise<void>((resolve) => { end = resolve; }).then(() => { order.push("other"); }));
		const deps = { ...makeDeps(), inTurn: turns };
		deps.runCanonical.mockImplementation(async () => {
			order.push("this");
			return {};
		});

		const run = runQuickDispatch(intent, deps as never);
		await Promise.resolve();
		expect(order).toEqual([]);
		end();
		await Promise.all([other, run]);
		expect(order).toEqual(["other", "this"]);
	});
});

describe("followQuickDispatchIntents", () => {
	const pending = (id: string): QuickDispatchIntentV1 => ({ ...intent, intentId: id });
	const failed: QuickDispatchIntentV1 = {
		...pending("qd_failed"),
		state: "failed",
		failure: { code: "x", message: "x", atMs: 1 },
	};
	function follow(intents: QuickDispatchIntentV1[]) {
		const listeners = new Set<() => void>();
		const deps = {
			readIntents: () => intents,
			subscribe: (listener: () => void) => {
				listeners.add(listener);
				return () => listeners.delete(listener);
			},
			run: vi.fn(async (_intent: QuickDispatchIntentV1) => {}),
		};
		const stop = followQuickDispatchIntents(deps);
		const ran = () => deps.run.mock.calls.map(([one]) => one.intentId);
		const changed = () => {
			for (const listener of listeners) listener();
		};
		return { deps, stop, ran, changed, listeners };
	}
	beforeEach(() => {
		vi.useFakeTimers();
	});
	afterEach(() => {
		vi.useRealTimers();
	});

	it("runs every start that was cut, all at once, and no failed one", () => {
		expect(follow([pending("qd_a"), failed, pending("qd_b")]).ran()).toEqual(["qd_a", "qd_b"]);
	});

	it("keeps running the others when one rejects", async () => {
		const said = vi.spyOn(console, "error").mockImplementation(() => {});
		const intents = [pending("qd_a")];
		const { deps, ran, changed } = follow(intents);
		deps.run.mockRejectedValue(new Error("lost"));
		intents.push(pending("qd_b"));
		changed();
		await vi.advanceTimersByTimeAsync(5_000);
		expect(ran()).toEqual(["qd_a", "qd_a", "qd_b"]);
		expect(said).toHaveBeenCalled();
	});

	it("leaves a new start to the window that wrote it, for five seconds", () => {
		const intents: QuickDispatchIntentV1[] = [];
		const { ran, changed } = follow(intents);
		intents.push(pending("qd_new"));
		changed();

		vi.advanceTimersByTime(4_999);
		expect(ran()).toEqual([]);
		vi.advanceTimersByTime(1);
		expect(ran()).toEqual(["qd_new"]);
	});

	it("ends", () => {
		const intents: QuickDispatchIntentV1[] = [];
		const { ran, changed, stop, listeners } = follow(intents);
		intents.push(pending("qd_new"));
		changed();
		stop();
		vi.advanceTimersByTime(60_000);
		expect(ran()).toEqual([]);
		expect(listeners.size).toBe(0);
	});
});

describe("SSH dispatch pipeline", () => {
 const host = { id: "host-a", name: "Build", host: "build.test", user: "dev", port: 22, auth: "auto" as const };
 const remote = { ...project, kind: "ssh" as const, sshHostId: host.id };
 const remoteTarget = { hostId: host.id, path: remote.path, host: host.host, user: host.user, port: host.port, registrationGeneration: null, sshConfigAlias: null };
 it.each([false, true])("dispatches on SSH with all choices (worktree=%s)", async (useWorktree) => {
  const deps = makeDeps();
  // The Host has no backend.
  deps.prepareCanonical.mockResolvedValue(null);
  deps.readState = () => ({ projects: [remote], agents: [], accounts: [codexWork], sshHosts: [host], uiPrefs: { defaultAgentPane: "terminal" } });
  await runQuickDispatch({ ...intent, providerId: "codex", accountId: codexWork.id, permissionOverride: "auto_edit", useWorktree, remoteTarget }, deps as never);
  expect(deps.fail).not.toHaveBeenCalled();
  expect(deps.runRemote).toHaveBeenCalledWith(expect.objectContaining({ project: remote, provider: "codex", model: "opus", effort: "xhigh", accountId: codexWork.id, permissionOverride: "auto_edit", useWorktree, prompt: expect.stringContaining("/att/1.png") }), expect.anything(), remoteTarget);
  expect(deps.suggestName).not.toHaveBeenCalled();
  if (useWorktree) {
   expect(deps.resolveBaseRef).toHaveBeenCalledWith(remote);
   expect(deps.probeSetup).toHaveBeenCalledWith(remote);
  }
  expect(deps.complete).toHaveBeenCalledWith(intent.intentId);
 });
 it("refuses a host change or a missing pinned SSH target", async () => {
  for (const target of [undefined, { ...remoteTarget, host: "other.test" }]) {
   const deps = makeDeps();
   deps.readState = () => ({ projects: [remote], agents: [], accounts: [], sshHosts: [host] });
   await runQuickDispatch({ ...intent, useWorktree: false, remoteTarget: target }, deps as never);
   expect(deps.fail).toHaveBeenCalledWith(intent.intentId, expect.objectContaining({ code: "quick_dispatch_target_changed" }));
   expect(deps.runRemote).not.toHaveBeenCalled();
   expect(deps.runCanonical).not.toHaveBeenCalled();
  }
 });
 it("starts through the Host's backend when it has one, and never beside it", async () => {
  const deps = makeDeps();
  deps.runCanonical.mockResolvedValue({ run: { agentId: "agent-host" }, disposition: "pane" });
  deps.readState = () => ({ projects: [remote], agents: [], accounts: [], sshHosts: [host] });
  await runQuickDispatch({ ...intent, remoteTarget }, deps as never);
  expect(deps.runCanonical).toHaveBeenCalledWith(expect.objectContaining({ project: remote }), expect.anything());
  expect(deps.complete).toHaveBeenCalledWith(intent.intentId);

  const unreachable = makeDeps();
  unreachable.prepareCanonical.mockRejectedValue(Object.assign(new Error("can't be reached"), { code: "backend_transport_ssh_failed" }));
  unreachable.readState = deps.readState;
  await runQuickDispatch({ ...intent, remoteTarget }, unreachable as never);
  expect(unreachable.fail).toHaveBeenCalledWith(intent.intentId, expect.objectContaining({ code: "backend_transport_ssh_failed" }));

  expect(deps.runRemote).not.toHaveBeenCalled();
  expect(unreachable.runRemote).not.toHaveBeenCalled();
 });
 it("never starts a second agent when the Host's profile changes after the backend took the Run", async () => {
  const lost = Object.assign(new Error("outcome unknown"), { details: { retry: "same_intent" } });
  const states = { projects: [remote], agents: [], accounts: [], sshHosts: [host] };

  // Within one run: the second attempt finds no single profile for the Host.
  const deps = makeDeps();
  let claimed: "backend" | "app" | undefined;
  deps.claimStart.mockImplementation((_intentId, starter) => (claimed ??= starter));
  deps.readState = () => states;
  deps.runCanonical.mockRejectedValue(lost);
  deps.prepareCanonical.mockImplementationOnce(async (input) => ({ input })).mockResolvedValue(null);
  await runQuickDispatch({ ...intent, remoteTarget }, deps as never);

  // After a restart: the journal remembers.
  const resumed = makeDeps();
  resumed.claimStart.mockReturnValue("backend");
  resumed.readState = () => states;
  resumed.prepareCanonical.mockResolvedValue(null);
  await runQuickDispatch({ ...intent, remoteTarget, startedBy: "backend" }, resumed as never);

  for (const { fail, runRemote } of [deps, resumed]) {
   expect(fail).toHaveBeenCalledWith(intent.intentId, expect.objectContaining({
    code: "quick_dispatch_target_changed",
    message: t("agents.quickDispatch.targetChanged"),
   }));
   expect(runRemote).not.toHaveBeenCalled();
  }
 });
 it("leaves a dispatch the app took to the app before its agent is registered", async () => {
  const deps = makeDeps();
  deps.readState = () => ({ projects: [remote], agents: [], accounts: [], sshHosts: [host] });
  await runQuickDispatch({ ...intent, remoteTarget, startedBy: "app" }, deps as never);
  expect(deps.prepareCanonical).not.toHaveBeenCalled();
  expect(deps.runRemote).toHaveBeenCalledOnce();
 });
 it("finishes an agent the app had begun, even when the Host has a backend by now", async () => {
  const deps = makeDeps();
  const begun = { id: quickDispatchAgentId(intent.intentId), projectId: remote.id, name: "begun" };
  deps.readState = () => ({ projects: [remote], agents: [begun], accounts: [], sshHosts: [host] }) as never;
  await runQuickDispatch({ ...intent, remoteTarget }, deps as never);
  expect(deps.runCanonical).not.toHaveBeenCalled();
  expect(deps.runRemote).toHaveBeenCalledOnce();
 });
});
