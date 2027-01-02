import { beforeEach, describe, expect, it } from "vitest";

import { HostBackendUnavailableError } from "@/lib/agents/hostBackendFailure";
import { startFailureDetails } from "@/lib/agents/startStepFailure";
import { setLang, t } from "@/lib/i18n";
import { DureAgentRunError } from "@/lib/ipc/dureAgentRun";
import { backendIsGoneHere, quickDispatchFailureCode, quickDispatchFailureMessage } from "./quickDispatchFailure";

const refused = (detail: unknown, errorCode = "claude_conversation_runtime_no_room") =>
	Object.assign(new Error("general"), {
		code: "agent_run_stage_failed",
		details: { errorCode, detail },
	});
const ROOM = "Claude's chat runtime needs 308 MB in this host's home, and 205 MB is free.";

describe("a provider refusing a start before a step is recorded", () => {
	const preflight = "agent_spawn_provider_preflight_failed";
	const unavailable = "agent_spawn_provider_unavailable";
	beforeEach(() => setLang("en"));

	it.each([
		[preflight, "provider_executable_unavailable", "programMissing"],
		[preflight, "permission_mode_unsupported", "permissionUnsupported"],
		[preflight, "model_selection_unsupported", "modelUnsupported"],
		[preflight, "effort_selection_unsupported", "effortUnsupported"],
		[preflight, "provider_runtime_integration_unavailable", "terminalReport"],
		[preflight, "provider_runtime_integration_invalid", "terminalReport"],
		[preflight, "provider_runtime_integration_unsupported", "terminalReport"],
		[preflight, "provider_launch_settings_unavailable", "settingsUnavailable"],
		[preflight, "provider_launch_settings_unsupported", "terminalReport"],
		[preflight, "launch_plan_missing", "terminalReport"],
		[preflight, "conversation_resume_identity_invalid", "resumeUnsupported"],
		[preflight, "conversation_resume_unsupported", "resumeUnsupported"],
		[unavailable, "provider_executable_not_found", "programMissing"],
		[unavailable, "provider_executable_not_executable", "programBlocked"],
		[unavailable, "provider_executable_lookup_failed", "programUnreadable"],
		[unavailable, "provider_executable_path_missing", "pathMissing"],
		[preflight, "unrecognized_check", "general"],
		[unavailable, "constructor", "general"],
	])("explains %s / %s here and on the named server", (code, reasonCode, key) => {
		const cause = new DureAgentRunError(code, `provider preflight check failed: ${reasonCode}`, { reasonCode });
		for (const host of [null, "Build box"]) {
			const place = /^(program|path|terminal|settings)/.test(key) ? (host ? "There" : "Here") : "";
			const id = `agents.startFailure.${key}${place}`;
			const message = quickDispatchFailureMessage(cause, host);
			expect(message).toBe(t(id, { host: host ?? "" }));
			expect(message).not.toBe(id);
			expect(message).not.toMatch(/_|execution host|\{host\}/);
			if (place) expect(message).toContain(host ?? "this computer");
		}
		expect(startFailureDetails(cause)).toBe(`${code}\n${reasonCode}`);
		expect(quickDispatchFailureCode(cause)).toBe(reasonCode);
	});

	it.each(["integration_document_missing", "integration_provider_unpublished"])(
		"suggests restarting Dure for %s only without a file fault", (requirement) => {
			const reasonCode = "provider_runtime_integration_unavailable";
			const details = { reasonCode, requirement };
			const cause = (extra = {}) => ({ code: preflight, details: { ...details, ...extra } });
			expect(quickDispatchFailureMessage(cause(), null)).toBe(t("agents.startFailure.terminalSetupHere"));
			expect(quickDispatchFailureMessage(cause(), "Box")).toBe(t("agents.startFailure.terminalSetupThere", { host: "Box" }));
			expect(quickDispatchFailureMessage(cause({ integrationFault: { problem: "invalid" } }), null))
				.toBe(t("agents.startFailure.terminalReportHere"));
		},
	);

	it.each([
		["claude", "terminalUseChat"],
		["codex", "terminalUseChat"],
		["pi", "terminalUseChat"],
		["cursor", "terminalReport"],
		["not-an-agent", "terminalReport"],
	])("offers Chat for a terminal that %s can't start in, where it has one", (providerId, key) => {
		const cause = new DureAgentRunError(preflight, "refused", { reasonCode: "launch_plan_missing", providerId });
		expect(quickDispatchFailureMessage(cause, null)).toBe(t(`agents.startFailure.${key}Here`));
		expect(quickDispatchFailureMessage(cause, "Box")).toBe(t(`agents.startFailure.${key}There`, { host: "Box" }));
	});

	it("doesn't guess from a missing, malformed or unrelated reason", () => {
		for (const reasonCode of [undefined, null, 1, "backend_transport_timeout", "provider_executable_not_found"]) {
			const cause = Object.assign(new Error("provider preflight check failed"), { code: preflight, details: { reasonCode } });
			expect(quickDispatchFailureMessage(cause, null)).toBe(t("agents.startFailure.general"));
		}
		const other = Object.assign(new Error("Unrelated"), { code: "other", details: { reasonCode: "model_selection_unsupported" } });
		expect(quickDispatchFailureMessage(other, null)).toBe("Unrelated");
	});
});

describe("what a person reads about a start that failed", () => {
	it.each(["workspace_git_unavailable", "worktree_git_unavailable"])("says that Git can't be run, before a step is recorded (%s)", (code) => {
		const cause = Object.assign(new Error(code), { code });
		expect(quickDispatchFailureMessage(cause, null)).toBe(t("agents.startFailure.gitUnavailableHere"));
		expect(quickDispatchFailureMessage(cause, "build-box")).toBe(t("agents.startFailure.gitUnavailableThere", { host: "build-box" }));
		expect(quickDispatchFailureCode(cause)).toBe(code);
		expect(startFailureDetails(cause)).toBe(code);
	});

	it("distinguishes a late start from an unanswered status on either computer", () => {
		const late = "backend_transport_timeout";
		const failed = (code: string, details = {}) => Object.assign(new Error("late"), { code, details });
		for (const host of [null, "build-box"]) {
			const deadline = failed("backend_request_deadline_exceeded");
			expect(quickDispatchFailureMessage(deadline, host)).toBe(t("agents.quickDispatch.startUnconfirmed"));
			const applied = failed("agent_run_outcome_unknown", { applyCode: late });
			expect(quickDispatchFailureMessage(applied, host)).toBe(t("agents.quickDispatch.startUnconfirmed"));
			const delayed = failed("agent_run_outcome_unknown", { applyCode: late, statusCode: "backend_request_deadline_exceeded" });
			expect(quickDispatchFailureMessage(delayed, host)).toBe(t("agents.quickDispatch.startUnconfirmed"));
			expect(quickDispatchFailureMessage(failed(late), host)).toBe(
				host ? t("agents.hostBackend.unreachable", { host, page: t("settings.nav.servers") }) : t("agents.quickDispatch.unreachableHere"),
			);
			const unknown = failed("agent_run_outcome_unknown", { applyCode: late, statusCode: late });
			expect(quickDispatchFailureMessage(unknown, host)).toBe(
				host ? t("agents.hostBackend.unreachable", { host, page: t("settings.nav.servers") }) : t("agents.quickDispatch.unreachableHere"),
			);
		}
	});

	it("preserves the Host and Settings message when preparation times out before a start", () => {
		const timeout = Object.assign(new Error("late"), { code: "backend_transport_timeout" });
		const wrapped = new HostBackendUnavailableError({ name: "Build" }, "unreachable", timeout);
		for (const host of [null, "build-box"]) {
			expect.soft(quickDispatchFailureMessage(wrapped, host)).toBe(t("agents.hostBackend.unreachable", { host: "Build", page: t("settings.nav.servers") }));
		}
	});

	it("is the numbers alone for a home without room, with the computer's name", () => {
		expect(quickDispatchFailureMessage(refused(ROOM), null)).toBe(
			t("agents.quickDispatch.claudeRoomHere", { needed: "308", free: "205" }),
		);
		expect(quickDispatchFailureMessage(refused(ROOM), "build-box")).toBe(
			t("agents.quickDispatch.claudeRoom", { needed: "308", free: "205", host: "build-box" }),
		);
	});

	it("names the folder to delete for a program of Claude's that was changed", () => {
		const folder = "/Users/kim/My Dure/runtimes/claude-code/sdk-0.3.346/cli-2.1.346/darwin-arm64";
		const changed = (detail: unknown) => refused(detail, "claude_conversation_runtime_changed");
		const said = `Claude's program was changed after Dure installed it, so Dure doesn't run it. Delete the folder ${folder} on this host and start the chat again: Dure then downloads the program again.`;

		expect(quickDispatchFailureMessage(changed(said), null)).toBe(
			t("agents.quickDispatch.claudeChangedHere", { folder }),
		);
		expect(quickDispatchFailureMessage(changed(said), "build-box")).toBe(
			t("agents.quickDispatch.claudeChanged", { folder, host: "build-box" }),
		);
		expect(quickDispatchFailureMessage(changed("Claude's program was changed."), null)).toBe(
			"Claude's program was changed.",
		);
		expect(quickDispatchFailureMessage(changed(undefined), null)).toBe(t("agents.startFailure.general"));
	});

	it.each([
		String.raw`C:\Users\Kim Lee\My Dure\claude`,
		String.raw`\\server\share\My Dure\claude`,
	])("keeps the whole Windows folder %s in the translated sentence", (folder) => {
		const changed = (path: string) => refused(
			`Delete the folder ${path} on this host and start the chat again`,
			"claude_conversation_runtime_changed",
		);
		expect(quickDispatchFailureMessage(changed(folder), null)).toBe(t("agents.quickDispatch.claudeChangedHere", { folder }));
		expect(quickDispatchFailureMessage(changed(folder), "Box")).toBe(t("agents.quickDispatch.claudeChanged", { folder, host: "Box" }));
		expect(quickDispatchFailureMessage(changed("C:relative"), null)).toBe(changed("C:relative").details.detail);
	});

	it("is the backend's own line where that says it in other words", () => {
		const full = "Claude's chat runtime needs 308 MB in this host's home, and it is full.";

		expect(quickDispatchFailureMessage(refused(full), "build-box")).toBe(full);
		expect(quickDispatchFailureMessage(refused(undefined), null)).toBe(t("agents.startFailure.general"));
	});

	it("names the computer that gave no answer, to the start or to what became of it", () => {
		const lost = (code: string, details = {}) => Object.assign(new Error("Request failed."), { code, details });
		for (const cause of [
			lost("backend_transport_unavailable"),
			lost("agent_run_outcome_unknown", { applyCode: "backend_transport_eof", statusCode: "backend_transport_unavailable" }),
		]) {
			expect(quickDispatchFailureMessage(cause, "build-box")).toBe(
				t("agents.hostBackend.unreachable", { host: "build-box", page: t("settings.nav.servers") }),
			);
			expect(quickDispatchFailureMessage(cause, null)).toBe(t("agents.quickDispatch.unreachableHere"));
		}
		for (const code of ["agent_run_transport_failed", "backend_transport_queue_timeout", "agent_run_outcome_unknown"]) {
			expect(quickDispatchFailureMessage(lost(code), "build-box")).toBe("Request failed.");
		}
	});

	it("says that this computer's backend isn't there, wherever the agent was to start", () => {
		const failed = (code: string, details = {}) => Object.assign(new Error("in English"), { code, details });
		for (const none of [
			failed("backend_transport_profile_unavailable"),
			failed("backend_transport_profile_unreadable"),
			failed("backend_reconcile_failed"),
			failed("agent_run_outcome_unknown", {
				applyCode: "backend_transport_unavailable",
				statusCode: "backend_transport_recovery_timeout",
			}),
		]) {
			for (const host of [null, "build-box"]) {
				expect(quickDispatchFailureMessage(none, host)).toBe(t("agents.quickDispatch.unreachableHere"));
			}
			expect(backendIsGoneHere(none)).toBe(true);
		}
		// It came back before the question, so the start is worth another try.
		expect(
			backendIsGoneHere(
				failed("agent_run_outcome_unknown", {
					applyCode: "backend_transport_recovery_timeout",
					statusCode: "backend_transport_eof",
				}),
			),
		).toBe(false);
	});

	it("keeps what a server's own failure says, with the way out", () => {
		const gone = new HostBackendUnavailableError({ name: "build-box" }, "gone", { code: "backend_transport_ssh_failed" });

		expect(quickDispatchFailureMessage(gone, "build-box")).toBe(t("agents.hostBackend.gone", { host: "build-box", page: t("settings.nav.servers") }));
	});

	it("is the general sentence where only a code came, and the failure's own message otherwise", () => {
		const bare = Object.assign(new Error("agent_spawn_store_busy"), { code: "agent_spawn_store_busy" });
		expect(quickDispatchFailureMessage(bare, null)).toBe(t("agents.startFailure.general"));
		expect(quickDispatchFailureMessage(refused(ROOM, "claude_conversation_host_attach_failed"), null)).toBe(t("agents.startFailure.general"));
		expect(quickDispatchFailureMessage("boom", null)).toBe("boom");
	});

	it("takes the most specific code", () => {
		expect(quickDispatchFailureCode(refused(ROOM))).toBe("claude_conversation_runtime_no_room");
		expect(quickDispatchFailureCode(Object.assign(new Error("x"), { code: "lost" }))).toBe("lost");
		expect(quickDispatchFailureCode(new Error("x"))).toBe("quick_dispatch_failed");
	});
});
