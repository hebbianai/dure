import { describe, expect, it } from "vitest";

import { HostBackendUnavailableError } from "@/lib/agents/hostBackendFailure";
import { t } from "@/lib/i18n";
import { backendIsGoneHere, quickDispatchFailureCode, quickDispatchFailureMessage } from "./quickDispatchFailure";

const refused = (detail: unknown, errorCode = "claude_conversation_runtime_no_room") =>
	Object.assign(new Error("general"), {
		code: "agent_run_stage_failed",
		details: { errorCode, detail },
	});
const ROOM = "Claude's chat runtime needs 308 MB in this host's home, and 205 MB is free.";

describe("what a person reads about a start that failed", () => {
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
