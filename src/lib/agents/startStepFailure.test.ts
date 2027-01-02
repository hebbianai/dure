import { describe, expect, it } from "vitest";

import { PROVIDERS } from "@/lib/agents/providerCatalog";
import { currentLang, t } from "@/lib/i18n";
import { startFailureDetails, startStepFailure } from "./startStepFailure";
import {
	startAgainCanHelp,
	startStepSentence as sentenceOf,
	type StartStepFailure,
} from "./startStepWords";

const startStepSentence = (step: StartStepFailure, hostName: string | null) => sentenceOf(step, hostName, t, currentLang());

const step = (over: Partial<StartStepFailure>): StartStepFailure => ({
	stage: "structured_launch",
	errorCode: "some_new_code",
	providerId: "claude",
	...over,
});
const claude = PROVIDERS.claude.label;

describe("the sentence of a failed step", () => {
	it("names the program and the computer for a step that starts it", () => {
		for (const [stage, here, there] of [
			["structured_launch", "agents.startFailure.chatHere", "agents.startFailure.chatThere"],
			["runtime_launch", "agents.startFailure.terminalHere", "agents.startFailure.terminalThere"],
		]) {
			expect(startStepSentence(step({ stage }), null)).toBe(t(here, { provider: claude }));
			expect(startStepSentence(step({ stage }), "build-box")).toBe(
				t(there, { provider: claude, host: "build-box" }),
			);
		}
	});

	it("says a program that did start could not be connected to", () => {
		for (const errorCode of ["agent_spawn_native_binding_failed", "agent_spawn_runtime_selection_failed"]) {
			expect(startStepSentence(step({ stage: "runtime_launch", errorCode }), null)).toBe(
				t("agents.startFailure.notConnected", { provider: claude }),
			);
		}
	});

	it("says what stopped a worktree, with its branch whole", () => {
		const worktree = (errorCode: string, detail?: string) =>
			startStepSentence(step({ stage: "worktree", branch: "agent/a-long-name", errorCode, detail }), null);

		expect(worktree("workspace_branch_already_checked_out")).toContain("agent/a-long-name");
		expect(worktree("workspace_git_timeout")).toBe(t("agents.startFailure.gitTimeout"));
		expect(worktree("workspace_git_unavailable")).toBe(t("agents.startFailure.gitUnavailableHere"));
		expect(worktree("workspace_repository_unavailable")).toBe(t("agents.startFailure.notRepository"));
		expect(worktree("workspace_lease_invalid", "evidence")).toBe(t("agents.startFailure.worktree"));
		expect(worktree("worktree_git_failed", "fatal: disk full")).toBe(
			`${t("agents.startFailure.worktree")} fatal: disk full`,
		);
		for (const long of ["x".repeat(201), "fatal: x; cleanup incomplete: worktree_git_failed: y"]) {
			expect(worktree("worktree_git_failed", long)).toBe(t("agents.startFailure.worktree"));
		}
	});

	it("words a worktree failure when the phone receives no branch name", () => {
		const words = (errorCode: string) => startStepSentence(step({ stage: "worktree", branch: null, errorCode }), "Mac");
		expect(words("workspace_git_timeout")).toBe(t("agents.startFailure.gitTimeout"));
		expect(words("workspace_branch_already_checked_out")).toBe(t("agents.startFailure.worktree"));
	});

	it("doesn't speak of a worktree where the start makes none", () => {
		expect(
			startStepSentence(step({ stage: "worktree", errorCode: "workspace_project_root_invalid" }), null),
		).toBe(t("agents.startFailure.general"));
	});

	it("doesn't say of a cloud agent that its program failed on this computer", () => {
		const cloud = (errorCode: string) =>
			startStepSentence({ ...step({ stage: "structured_launch", errorCode }), cloud: true }, null);

		expect(cloud("cloud_runtime_unsupported")).toBe(t("agents.startFailure.general"));
		expect(cloud("claude_conversation_credential_stale")).toBe(t("agents.startFailure.signIn"));
	});

	it("doesn't offer another account where the start keeps its own", () => {
		const cause = {
			code: "agent_run_stage_failed",
			details: { ...step({ errorCode: "claude_conversation_credential_stale" }), sameAccount: true },
		};

		expect(startStepSentence(startStepFailure(cause)!, null)).toBe(t("agents.startFailure.signInSameAccount"));
	});

	it("says what to do about a sign-in, whichever provider names it", () => {
		for (const errorCode of [
			"claude_conversation_credential_stale",
			"managed_provider_credential_unavailable",
			"codex_app_server_credential_unavailable",
		]) {
			expect(startStepSentence(step({ errorCode }), null)).toBe(t("agents.startFailure.signIn"));
			expect(startAgainCanHelp(errorCode)).toBe(false);
		}
	});

	it("says the message didn't arrive, and the general sentence for an unknown step", () => {
		expect(startStepSentence(step({ stage: "structured_prompt_delivery" }), null)).toBe(
			t("agents.startFailure.messageNotDelivered"),
		);
		expect(startStepSentence(step({ stage: "a_later_step" }), null)).toBe(t("agents.startFailure.general"));
	});

	it("never says a step's or a code's name", () => {
		for (const stage of ["worktree", "structured_launch", "runtime_launch", "prompt_delivery", "a_later_step"]) {
			expect(startStepSentence(step({ stage, detail: "stderr" }), "build-box")).not.toMatch(/_|stderr/);
		}
	});
});

it("keeps the step, the code and the evidence for a report", () => {
	const cause = Object.assign(new Error("words"), {
		code: "agent_run_stage_failed",
		details: { stage: "worktree", errorCode: "worktree_git_failed", detail: "fatal: x" },
	});

	expect(startStepFailure(cause)).toMatchObject({ stage: "worktree", errorCode: "worktree_git_failed" });
	expect(startFailureDetails(cause)).toBe("worktree\nworktree_git_failed\nfatal: x");
	for (const message of ["lost", t("agents.startFailure.general")]) {
		expect(startFailureDetails(Object.assign(new Error(message), { code: "lost" }))).toBe("lost");
	}
	expect(startFailureDetails(Object.assign(new Error("words"), { code: "lost" }))).toBeUndefined();
	expect(startFailureDetails(new Error("words"))).toBeUndefined();
});
