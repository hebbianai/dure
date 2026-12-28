import { beforeEach, describe, expect, it, vi } from "vitest";
import {
	beginQuickDispatchIntent,
	canRetryQuickDispatchFailure,
	claimQuickDispatchStart,
	completeQuickDispatchIntent,
	failQuickDispatchIntent,
	newQuickDispatchIntentId,
	pinQuickDispatchIntentResolution,
	readQuickDispatchIntents,
	reopenQuickDispatchIntent,
} from "@/lib/agents/quickDispatch/quickDispatchIntent";

const input = {
	promptText: "fix it",
	attachmentPaths: ["/a/1.png"],
	projectId: "p1",
	providerId: "claude" as const,
	accountId: null,
	model: null,
	effort: null,
	typedName: null,
};

describe("quick-dispatch intent journal", () => {
	beforeEach(() => localStorage.clear());
	it("retains the exact remote target across journal reload and refuses malformed targets", async () => {
		const remoteTarget = { hostId: "host", path: "/repo", host: "build.test", port: 22, user: "dev", registrationGeneration: "generation", sshConfigAlias: null };
		const intent = await beginQuickDispatchIntent({ ...input, remoteTarget });
		expect(readQuickDispatchIntents()[0].remoteTarget).toEqual(remoteTarget);
		for (const patch of [{ port: 0 }, { hostId: "" }, { path: "relative" }, { extra: true }]) {
			localStorage.setItem("dure:quick-dispatch-intents:v1", JSON.stringify({ schemaVersion: 1, intents: [{ ...intent, remoteTarget: { ...remoteTarget, ...patch } }] }));
			expect(readQuickDispatchIntents()).toEqual([]);
		}
	});
	it.each([false, true])("retains the worktree choice across reload and resolution (%s)", async (useWorktree) => {
		const intent = await beginQuickDispatchIntent({ ...input, useWorktree });
		const resolution = { resolvedName: "fix-it", resolvedBaseSha: useWorktree ? "a".repeat(40) : null, resolvedSetupCommand: null };
		await pinQuickDispatchIntentResolution(intent.intentId, resolution);
		expect(readQuickDispatchIntents()[0]).toMatchObject({ useWorktree, ...resolution });
		expect(await pinQuickDispatchIntentResolution(intent.intentId, { ...resolution, resolvedName: "other" })).toEqual(resolution);
	});

	it.each([
		{ useWorktree: false, resolvedBaseSha: "a".repeat(40) },
		{ useWorktree: true, resolvedBaseSha: null },
		{ useWorktree: false, resolvedSetupCommand: "pnpm install" },
	])("rejects resolution inconsistent with the selected worktree mode: %j", async (invalid) => {
		const intent = await beginQuickDispatchIntent(input);
		localStorage.setItem("dure:quick-dispatch-intents:v1", JSON.stringify({ schemaVersion: 1, intents: [{ ...intent, ...invalid }] }));
		expect(readQuickDispatchIntents()).toEqual([]);
	});

	it("keeps who starts the agent from the first attempt on", async () => {
		const { intentId } = await beginQuickDispatchIntent(input);
		expect(await claimQuickDispatchStart(intentId, "backend")).toBe("backend");
		expect(await claimQuickDispatchStart(intentId, "app")).toBe("backend");
		expect(readQuickDispatchIntents()[0]).toMatchObject({ startedBy: "backend" });
		await expect(claimQuickDispatchStart("qd_missing", "app")).rejects.toThrow(
			"quick_dispatch_intent_not_found",
		);
	});

	it("preserves the exact auto-edit permission in the journal", async () => {
		await beginQuickDispatchIntent({ ...input, permissionOverride: "auto_edit" } as Parameters<typeof beginQuickDispatchIntent>[0]);
		expect(readQuickDispatchIntents()[0]).toMatchObject({ permissionOverride: "auto_edit" });
	});

	it("preserves per-dispatch advanced choices across journal reload", async () => {
		const advanced = { ...input, permissionOverride: "require_approvals" as const, runSetup: false };
		await beginQuickDispatchIntent(advanced);
		expect(readQuickDispatchIntents()[0]).toMatchObject({ permissionOverride: "require_approvals", runSetup: false });
	});

	it.each([{ permissionOverride: "unknown" }, { runSetup: "false" }, { useWorktree: "false" }])("rejects malformed advanced choices on the journal boundary: %j", async (invalid) => {
		const intent = await beginQuickDispatchIntent(input);
		localStorage.setItem("dure:quick-dispatch-intents:v1", JSON.stringify({ schemaVersion: 1, intents: [{ ...intent, ...invalid }] }));
		expect(readQuickDispatchIntents()).toEqual([]);
	});

	it("does not invent overrides when reloading a legacy intent", async () => {
		await beginQuickDispatchIntent(input);
		const [stored] = readQuickDispatchIntents();
		expect(stored.permissionOverride).toBeUndefined();
		expect(stored.runSetup).toBeUndefined();
	});

	it("persists on begin and disappears on complete", async () => {
		const intent = await beginQuickDispatchIntent(input);
		expect(readQuickDispatchIntents()).toHaveLength(1);
		await completeQuickDispatchIntent(intent.intentId);
		expect(readQuickDispatchIntents()).toHaveLength(0);
	});

	it("marks failures with a code and keeps the record", async () => {
		const intent = await beginQuickDispatchIntent(input);
		await failQuickDispatchIntent(intent.intentId, {
			code: "x",
			message: "boom",
			atMs: 1,
		});
		const [stored] = readQuickDispatchIntents();
		expect(stored.state).toBe("failed");
		expect(stored.failure?.code).toBe("x");
	});

	it("drops malformed stored payloads instead of throwing", () => {
		localStorage.setItem("dure:quick-dispatch-intents:v1", "{not json");
		expect(readQuickDispatchIntents()).toEqual([]);
	});

	it("generates ids that satisfy the Rust intent-id rule", () => {
		expect(newQuickDispatchIntentId()).toMatch(/^qd_[a-f0-9]{32}$/);
	});

	it("bounds the stored intent count", async () => {
		for (let i = 0; i < 20; i += 1) await beginQuickDispatchIntent(input);
		expect(readQuickDispatchIntents().length).toBeLessThanOrEqual(16);
	});

	it("evicts the oldest intent first when the bound is exceeded", async () => {
		const ids: string[] = [];
		for (let i = 0; i < 17; i += 1) {
			ids.push((await beginQuickDispatchIntent(input)).intentId);
		}
		const stored = readQuickDispatchIntents().map((intent) => intent.intentId);
		expect(stored).toHaveLength(16);
		// oldest (first-created) id was evicted; the newest 16 remain, in order.
		expect(stored).not.toContain(ids[0]);
		expect(stored).toEqual(ids.slice(1));
	});

	it("completeQuickDispatchIntent also removes a failed record", async () => {
		const intent = await beginQuickDispatchIntent(input);
		await failQuickDispatchIntent(intent.intentId, {
			code: "x",
			message: "boom",
			atMs: 1,
		});
		await completeQuickDispatchIntent(intent.intentId);
		expect(readQuickDispatchIntents()).toHaveLength(0);
	});

	it("drops the whole set when the stored envelope shape is wrong", async () => {
		await beginQuickDispatchIntent(input);
		localStorage.setItem(
			"dure:quick-dispatch-intents:v1",
			JSON.stringify({ schemaVersion: 1, intents: [{ nope: true }] }),
		);
		expect(readQuickDispatchIntents()).toEqual([]);
	});

	it("round-trips every stored field including attachments and overrides", async () => {
		const intent = await beginQuickDispatchIntent({
			promptText: "do the thing",
			attachmentPaths: ["/a/1.png", "/a/2.png"],
			projectId: "p2",
			providerId: "codex" as const,
			model: "gpt-5",
			effort: "xhigh",
			accountId: "acc-codex-work",
			typedName: "my-task",
		});
		const [stored] = readQuickDispatchIntents();
		expect(stored).toEqual({
			schemaVersion: 1,
			intentId: intent.intentId,
			createdAtMs: intent.createdAtMs,
			promptText: "do the thing",
			attachmentPaths: ["/a/1.png", "/a/2.png"],
			projectId: "p2",
			providerId: "codex",
			model: "gpt-5",
			effort: "xhigh",
			accountId: "acc-codex-work",
			typedName: "my-task",
			state: "pending",
		});
	});

	// F4: the on-disk attachment directory is named after the id the overlay
	// pre-generates before the journal write, so the journal must be able to
	// reuse that exact id instead of minting its own.
	it("uses a supplied intentId instead of minting its own", async () => {
		const suppliedId = newQuickDispatchIntentId();
		const intent = await beginQuickDispatchIntent(input, suppliedId);
		expect(intent.intentId).toBe(suppliedId);
		const [stored] = readQuickDispatchIntents();
		expect(stored.intentId).toBe(suppliedId);
	});

	it("rejects a supplied intentId that doesn't match the qd_<hex32> shape", async () => {
		await expect(beginQuickDispatchIntent(input, "not-a-valid-id")).rejects.toThrow();
		expect(readQuickDispatchIntents()).toHaveLength(0);
	});

	// F3: attachment-only dispatch (empty task text, at least one attachment)
	// must be accepted — the assembled prompt (buildQuickDispatchPrompt) is
	// non-empty from the attachment reference lines alone.
	it("accepts empty promptText when at least one attachment is present", async () => {
		const intent = await beginQuickDispatchIntent({
			...input,
			promptText: "",
			attachmentPaths: ["/a/1.png"],
		});
		expect(intent.promptText).toBe("");
		expect(readQuickDispatchIntents()).toHaveLength(1);
	});

	it("still rejects empty promptText with no attachments", async () => {
		await expect(beginQuickDispatchIntent({
				...input,
				promptText: "",
				attachmentPaths: [],
			})).rejects.toThrow();
		expect(readQuickDispatchIntents()).toHaveLength(0);
	});

	it("rejects a model longer than the shared transport bound", async () => {
		await expect(beginQuickDispatchIntent({ ...input, model: "a".repeat(257) })).rejects.toThrow();
	});

	it("persists a namespaced model at the shared transport boundary", async () => {
		const model = `provider/${"a".repeat(247)}`;
		const intent = await beginQuickDispatchIntent({
			...input,
			model,
		});
		expect(intent.model).toBe(model);
		expect(readQuickDispatchIntents()[0].model).toBe(model);
	});

	it("rejects an effort that breaks the transport selection rule", async () => {
		await expect(beginQuickDispatchIntent({ ...input, effort: "-bad effort-" })).rejects.toThrow();
		await expect(beginQuickDispatchIntent({ ...input, effort: "a".repeat(65) })).rejects.toThrow();
	});

	// Effort is a later addition to the v1 record: journal entries written
	// before it existed carry no `effort` key and must stay readable.
	it("keeps reading records journaled before the effort field existed", async () => {
		const intent = await beginQuickDispatchIntent(input);
		const raw = localStorage.getItem("dure:quick-dispatch-intents:v1");
		expect(raw).not.toBeNull();
		expect(raw).not.toContain('"effort"');
		const [stored] = readQuickDispatchIntents();
		expect(stored.intentId).toBe(intent.intentId);
		expect(stored.effort).toBeUndefined();
	});

	it("keeps reading records journaled before credential selection existed", async () => {
		const intent = await beginQuickDispatchIntent(input);
		const key = "dure:quick-dispatch-intents:v1";
		const journal = JSON.parse(localStorage.getItem(key) ?? "") as {
			intents: Array<Record<string, unknown>>;
		};
		delete journal.intents[0].accountId;
		localStorage.setItem(key, JSON.stringify(journal));

		const [stored] = readQuickDispatchIntents();
		expect(stored.intentId).toBe(intent.intentId);
		expect(stored.accountId).toBeUndefined();
	});

	it("rejects an invalid credential identifier", async () => {
		await expect(beginQuickDispatchIntent({ ...input, accountId: "bad\ncredential" })).rejects.toThrow();
		await expect(beginQuickDispatchIntent({ ...input, accountId: "" })).rejects.toThrow();
	});

	it("preserves a legacy partial resolution while filling its missing inputs", async () => {
		const intent = await beginQuickDispatchIntent(input);
		const key = "dure:quick-dispatch-intents:v1";
		const journal = JSON.parse(localStorage.getItem(key) ?? "") as {
			intents: Array<Record<string, unknown>>;
		};
		journal.intents[0].resolvedName = "legacy-name";
		localStorage.setItem(key, JSON.stringify(journal));

		const [legacy] = readQuickDispatchIntents();
		expect(legacy.resolvedName).toBe("legacy-name");
		const pinned = await pinQuickDispatchIntentResolution(intent.intentId, {
			resolvedName: "new-name",
			resolvedBaseSha: "a".repeat(40),
			resolvedSetupCommand: null,
		});

		expect(pinned).toEqual({
			resolvedName: "legacy-name",
			resolvedBaseSha: "a".repeat(40),
			resolvedSetupCommand: null,
		});
	});

	// F2: the derived request is pinned onto an existing intent so
	// a resume after a crash reuses them instead of re-deriving possibly
	// different values.
	describe("pinQuickDispatchIntentResolution", () => {
		it("pins name, base SHA, and setup decision together", async () => {
			const intent = await beginQuickDispatchIntent(input);
			const sha = "a".repeat(40);
			const pinned = await pinQuickDispatchIntentResolution(intent.intentId, {
				resolvedName: "fix-sidebar-flicker",
				resolvedBaseSha: sha,
				resolvedSetupCommand: null,
			});
			const [stored] = readQuickDispatchIntents();
			expect(pinned).toEqual({
				resolvedName: "fix-sidebar-flicker",
				resolvedBaseSha: sha,
				resolvedSetupCommand: null,
			});
			expect(stored.resolvedName).toBe("fix-sidebar-flicker");
			expect(stored.resolvedBaseSha).toBe(sha);
			expect(stored.resolvedSetupCommand).toBeNull();
		});

		it("returns the first resolution instead of overwriting its authority", async () => {
			const intent = await beginQuickDispatchIntent(input);
			const first = await pinQuickDispatchIntentResolution(intent.intentId, {
				resolvedName: "fix-sidebar-flicker",
				resolvedBaseSha: "b".repeat(40),
				resolvedSetupCommand: null,
			});
			const second = await pinQuickDispatchIntentResolution(intent.intentId, {
				resolvedName: "fix-terminal-flicker",
				resolvedBaseSha: "c".repeat(40),
				resolvedSetupCommand: "pnpm install",
			});
			const [stored] = readQuickDispatchIntents();
			expect(second).toEqual(first);
			expect(stored.resolvedName).toBe("fix-sidebar-flicker");
			expect(stored.resolvedBaseSha).toBe("b".repeat(40));
			expect(stored.resolvedSetupCommand).toBeNull();
		});

		it("rejects a resolvedName that fails the canonical agent-name rule", async () => {
			const intent = await beginQuickDispatchIntent(input);
			await expect(pinQuickDispatchIntentResolution(intent.intentId, {
					resolvedName: "Not Canonical!",
					resolvedBaseSha: "b".repeat(40),
					resolvedSetupCommand: null,
				})).rejects.toThrow();
		});

		it("rejects a resolvedBaseSha that isn't a full commit SHA", async () => {
			const intent = await beginQuickDispatchIntent(input);
			await expect(pinQuickDispatchIntentResolution(intent.intentId, {
					resolvedName: "fix-sidebar-flicker",
					resolvedBaseSha: "not-a-sha",
					resolvedSetupCommand: null,
				})).rejects.toThrow();
		});

		it("throws when the intent doesn't exist", async () => {
			await expect(pinQuickDispatchIntentResolution("qd_missing", {
					resolvedName: "x",
					resolvedBaseSha: "b".repeat(40),
					resolvedSetupCommand: null,
				})).rejects.toThrow();
		});
	});

	describe("a start that failed", () => {
		it("is kept with words the journal takes, whatever the failure said", async () => {
			for (const [said, kept] of [
				["a\u0000b\u001b[31mred\r\nnext", "ab[31mred\nnext"],
				["\uD55C".repeat(5_000), "\uD55C".repeat(1_000)],
				["", "agent_spawn_failed"],
			]) {
				const { intentId } = await beginQuickDispatchIntent(input);
				await failQuickDispatchIntent(intentId, { code: "agent_spawn_failed", message: said, atMs: 1 });
				const stored = readQuickDispatchIntents().find((one) => one.intentId === intentId);
				expect(stored).toMatchObject({ state: "failed", failure: { message: kept } });
			}
			const { intentId } = await beginQuickDispatchIntent(input);
			await failQuickDispatchIntent(intentId, { code: "\u0000", message: "why", atMs: 1 });
			const stored = readQuickDispatchIntents().find((one) => one.intentId === intentId);
			expect(stored?.failure?.code).toBe("quick_dispatch_failed");
		});

		it("is under way again from the moment it is tried again, with the same request", async () => {
			vi.spyOn(Date, "now").mockReturnValue(1_000);
			const intent = await beginQuickDispatchIntent(input);
			await failQuickDispatchIntent(intent.intentId, { code: "x", message: "why", atMs: 2_000 });
			vi.spyOn(Date, "now").mockReturnValue(90_000);

			const again = await reopenQuickDispatchIntent(intent.intentId);

			expect(again).toEqual({ ...intent, createdAtMs: 90_000 });
			expect(readQuickDispatchIntents()).toEqual([again]);
			vi.spyOn(Date, "now").mockReturnValue(95_000);
			expect(await reopenQuickDispatchIntent(intent.intentId)).toEqual(again);
			vi.restoreAllMocks();
		});

		it("is forgotten before a start under way, when the journal is full", async () => {
			const ids: string[] = [];
			for (let index = 0; index < 16; index++) ids.push((await beginQuickDispatchIntent(input)).intentId);
			await failQuickDispatchIntent(ids[3], { code: "x", message: "why", atMs: 1 });

			ids.push((await beginQuickDispatchIntent(input)).intentId);
			expect(readQuickDispatchIntents().map(({ intentId }) => intentId)).toEqual(ids.filter((_, index) => index !== 3));
			ids.push((await beginQuickDispatchIntent(input)).intentId);
			expect(readQuickDispatchIntents().map(({ intentId }) => intentId)).toEqual(ids.filter((_, index) => index !== 3 && index !== 0));
		});
	});

	describe("canRetryQuickDispatchFailure and doNotReplay persistence", () => {
		it("round-trips doNotReplay failures and rejects retry for prompt-uncertain codes", async () => {
			const intent = await beginQuickDispatchIntent(input);
			await failQuickDispatchIntent(intent.intentId, {
				code: "agent_spawn_prompt_behind_workspace_trust",
				message: "trust the folder in its terminal",
				atMs: 123,
				doNotReplay: true,
			});
			const [stored] = readQuickDispatchIntents();
			expect(stored.failure).toEqual({
				code: "agent_spawn_prompt_behind_workspace_trust",
				message: "trust the folder in its terminal",
				atMs: 123,
				doNotReplay: true,
			});
			expect(canRetryQuickDispatchFailure(stored.failure)).toBe(false);
			expect(
				canRetryQuickDispatchFailure({
					code: "agent_spawn_prompt_behind_workspace_trust",
					message: "older persisted entry without flag",
					atMs: 123,
				}),
			).toBe(false);
			expect(
				canRetryQuickDispatchFailure({
					code: "agent_run_transport_failed",
					message: "transient",
					atMs: 123,
				}),
			).toBe(true);
		});
	});

	it("writes the chosen commit before a restart can select a different base and reads today's v1 beside it", async () => {
		const key = "dure:quick-dispatch-intents:v1";
		const old = {
			schemaVersion: 1, intentId: `qd_${"1".repeat(32)}`, createdAtMs: 12, state: "pending",
			promptText: "older", attachmentPaths: [], projectId: "proj", providerId: "codex",
			model: null, typedName: null, startedBy: "app", useWorktree: false,
		};
		localStorage.setItem(key, JSON.stringify({ schemaVersion: 1, intents: [old] }));
		const resolvedBaseSha = "a".repeat(40);
		const request = { ...input, useWorktree: true, resolvedBaseSha };
		const fresh = await beginQuickDispatchIntent(request);
		expect(readQuickDispatchIntents()).toEqual([old, { ...fresh, resolvedBaseSha }]);
		await expect(beginQuickDispatchIntent(request, fresh.intentId)).rejects.toThrow();
		expect(readQuickDispatchIntents()).toEqual([old, fresh]);
	});

	it("only the first window can replace the unsent message on the same sign-in failure", async () => {
		const { intentId } = await beginQuickDispatchIntent(input);
		await claimQuickDispatchStart(intentId, "app");
		await pinQuickDispatchIntentResolution(intentId, {
			resolvedName: "agent",
			resolvedBaseSha: "a".repeat(40),
			resolvedSetupCommand: "setup",
		});
		const fail = () =>
			failQuickDispatchIntent(intentId, {
				code: "account_server_sign_in_needed",
				message: "Sign in",
				atMs: 123,
			});
		await fail();
		const [expected] = readQuickDispatchIntents();
		const edit = (promptText: string) =>
			reopenQuickDispatchIntent(intentId, undefined, {
				expected,
				promptText,
				attachmentPaths: ["/uploaded"],
				stillCurrent: () => true,
			});
		const first = edit("new words");
		const second = edit("stale words");
		const saved = await first;
		await expect(second).rejects.toThrow();
		expect(saved).toMatchObject({
			intentId,
			state: "pending",
			startedBy: "app",
			resolvedName: "agent",
			resolvedBaseSha: "a".repeat(40),
			resolvedSetupCommand: "setup",
			promptText: "new words",
			attachmentPaths: ["/uploaded"],
		});
		expect(readQuickDispatchIntents()).toEqual([saved]);
		await fail();
		await expect(edit("stale again")).rejects.toThrow();
		expect(readQuickDispatchIntents()[0].promptText).toBe("new words");
	});

	it("never replaces another kind of failure with an edited message", async () => {
		const { intentId } = await beginQuickDispatchIntent(input);
		await claimQuickDispatchStart(intentId, "app");
		await failQuickDispatchIntent(intentId, { code: "other", message: "Other", atMs: 123 });
		const [expected] = readQuickDispatchIntents();
		await expect(
			reopenQuickDispatchIntent(intentId, undefined, {
				expected,
				promptText: "changed",
				attachmentPaths: [],
				stillCurrent: () => true,
			}),
		).rejects.toThrow();
		expect(readQuickDispatchIntents()).toEqual([expected]);
	});

	it("refuses to reopen a start whose message might already be there", async () => {
		const { intentId } = await beginQuickDispatchIntent(input);
		await failQuickDispatchIntent(intentId, {
			code: "agent_run_prompt_uncertain", message: "Check delivery.", atMs: 12, doNotReplay: true,
		});
		await expect(reopenQuickDispatchIntent(intentId)).rejects.toThrow();
		expect(readQuickDispatchIntents()[0].state).toBe("failed");
	});
});
