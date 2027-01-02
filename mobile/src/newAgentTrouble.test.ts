import { describe, expect, it } from "vitest";
import { newFailed } from "../qa/newAgentFixture";
import { t } from "./i18n";
import { newAgentRefusal, newAgentTrouble } from "./newAgentTrouble";

const failed = (stage: string, code: string, detail?: string) =>
	newAgentTrouble(newFailed(stage, code, detail).receipt!, "Laptop");
const next = t("new.runBlocked");
const claude = { provider: "Claude Code", host: "Laptop" };

describe("a start on the phone that needs the person", () => {
	it.each([
		["worktree", "workspace_branch_already_checked_out", undefined, "branchOpen", { branch: "agent/improve-the-sign-in" }],
		["worktree", "workspace_git_timeout", undefined, "gitTimeout", {}],
		["worktree", "workspace_git_unavailable", undefined, "gitUnavailableThere", { host: "Laptop" }],
		["worktree", "workspace_repository_unavailable", undefined, "notRepository", {}],
		["worktree", "some_code", undefined, "worktree", {}],
		["structured_launch", "claude_conversation_credential_stale", undefined, "signInSameAccount", {}],
		["structured_launch", "agent_runtime_workspace_unavailable", undefined, "folderGone", {}],
		["structured_launch", "some_code", undefined, "chatThere", claude],
		["runtime_launch", "some_code", undefined, "terminalThere", claude],
		["runtime_launch", "agent_spawn_native_binding_failed", undefined, "notConnected", claude],
		["structured_prompt_delivery", "some_code", undefined, "messageNotDelivered", {}],
		["a_new_step", "some_code", undefined, "general", {}],
	])("words %s / %s from its own catalog", (stage, code, detail, key, vars) => {
		const id = `agents.startFailure.${key}`;
		const said = t(id, vars);
		expect(said).not.toBe(id);
		expect(failed(stage, code, detail)).toEqual({ said, next, details: `${stage}\n${code}` });
	});

	it("names the computer that has no room for Claude's program", () => {
		const { said } = failed(
			"structured_launch",
			"claude_conversation_runtime_no_room",
			"needs 250 MB in this host's home, and 90 MB is free",
		);
		expect(said).toBe(
			t("agents.quickDispatch.claudeRoom", { needed: "250", free: "90", host: "Laptop" }),
		);
	});

	it("ends with the folder to delete, and nothing after it", () => {
		const { said } = failed(
			"structured_launch",
			"claude_conversation_runtime_changed",
			"Delete the folder /home/me/.dure/claude on this host and start the chat again",
		);
		expect(said).toBe(
			t("agents.quickDispatch.claudeChanged", { folder: "/home/me/.dure/claude", host: "Laptop" }),
		);
	});

	it("says where to answer when the start waits on its folder", () => {
		const waits = failed("structured_launch", "agent_spawn_waiting_for_folder_trust");
		expect(waits).toEqual({ next: t("new.folderWaiting"), folderQuestion: "operation-demo" });
		expect(waits.next).not.toBe("new.folderWaiting");
	});

	it("doesn't call a start failed whose end is unknown", () => {
		const { receipt } = newFailed("worktree", "some_code");
		expect(
			newAgentTrouble({ ...receipt!, state: "inspect_before_retry", recovery: { kind: "inspect_before_retry" } }, "Laptop"),
		).toEqual({ next });
	});
});

it("says that the computer can't run Git before it has a receipt", () => {
	const code = "workspace_git_unavailable";
	expect(newAgentRefusal({ code, message: code, disposition: "terminal" }, "Laptop")).toEqual({
		next: t("agents.startFailure.gitUnavailableThere", { host: "Laptop" }),
		details: code,
	});
});

it("explains a shutdown refusal in the phone language", () => {
	const refusal = newAgentRefusal({
		code: "agent_spawn_provider_unavailable", message: "server text", disposition: "terminal",
		details: { providerId: "codebuff", reasonCode: "provider_service_ended" },
	}, "Laptop");
	expect(refusal.next).toBe("Codebuff shut down on December 1, 2026. Choose another agent.");
});

it("explains project_accounts_not_allowed and unreadable refusals by code, never raw English (#4643)", () => {
	const notAllowed = newAgentRefusal(
		{ code: "project_accounts_not_allowed", message: "Raw backend English message", disposition: "terminal" },
		"Mac Studio",
		"claude",
		undefined,
		{ project: "Client Portal", account: "Personal" },
	);
	expect(notAllowed.next).toBe("Personal isn't one of Client Portal's accounts. Choose another account.");
	expect(notAllowed.next).not.toContain("Raw backend");

	const unreadable = newAgentRefusal(
		{ code: "project_accounts_unreadable", message: "Raw backend English message", disposition: "retry_same" },
		"Mac Studio",
		"claude",
		undefined,
		{ project: "Client Portal", account: "Personal" },
	);
	expect(unreadable.next).toBe(
		"Dure on Mac Studio can't read Client Portal's accounts, so no agent can start there. Choose them again on that computer, under Settings → Agents.",
	);
	expect(unreadable.next).not.toContain("Raw backend");
});

it.each(["home_path", "email", "login", "private_host", "key"])("uses the phone's own words for a refused cloud retry with %s", (kind) => {
	const error = { code: "cloud_task_private", message: "Raw backend message", disposition: "terminal" } as const;
	const refusal = (line: number) => newAgentRefusal({ ...error, details: { findings: [{ kind, line }] } }, "Laptop");
	// The words continue a sentence elsewhere, and are one here.
	const why = t(`talk.place.why.${kind}`);
	expect(refusal(2)).toEqual({ next: `T${why.slice(1)}` });
	if (kind === "email") expect(refusal(2).next).toBe("The task has an email address, so it wasn't sent to the cloud.");
	expect(refusal(-1)).toEqual({ next: t("new.cloud.notSent") });
});
