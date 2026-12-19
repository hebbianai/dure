import { describe, expect, it } from "vitest";

import { t } from "@/lib/i18n";
import { quickDispatchFailureCode, quickDispatchFailureMessage } from "./quickDispatchFailure";

const refused = (detail: unknown, errorCode = "claude_conversation_runtime_no_room") =>
	Object.assign(new Error("The agent could not start — step failed (code). Try again."), {
		code: "agent_run_stage_failed",
		details: { errorCode, detail },
	});
const ROOM = "Claude's chat runtime needs 308 MB in this host's home, and 205 MB is free.";

describe("what a person reads about a start that failed", () => {
	it("is the numbers alone for a home without room, with the computer's name", () => {
		expect(quickDispatchFailureMessage(refused(ROOM), null)).toBe(
			t("agents.quickDispatch.claudeRoomHere", { needed: "308", free: "205" }),
		);
		expect(quickDispatchFailureMessage(refused(ROOM), "build-box")).toBe(
			t("agents.quickDispatch.claudeRoom", { needed: "308", free: "205", host: "build-box" }),
		);
	});

	it("is the backend's own line where that says it in other words", () => {
		const full = "Claude's chat runtime needs 308 MB in this host's home, and it is full.";

		expect(quickDispatchFailureMessage(refused(full), "build-box")).toBe(full);
		expect(quickDispatchFailureMessage(refused(undefined), null)).toMatch(/^The agent could not start/);
	});

	it("names the computer that gave no answer", () => {
		for (const code of ["agent_run_outcome_unknown", "backend_transport_timeout"]) {
			const lost = Object.assign(new Error("The Dure backend Run request failed."), { code });
			expect(quickDispatchFailureMessage(lost, "build-box")).toBe(
				t("agents.quickDispatch.unreachable", { host: "build-box" }),
			);
			expect(quickDispatchFailureMessage(lost, null)).toBe(t("agents.quickDispatch.unreachableHere"));
		}
	});

	it("is the failure's own message otherwise", () => {
		expect(quickDispatchFailureMessage(refused(ROOM, "claude_conversation_host_attach_failed"), null)).toMatch(
			/^The agent could not start/,
		);
		expect(quickDispatchFailureMessage("boom", null)).toBe("boom");
	});

	it("takes the most specific code", () => {
		expect(quickDispatchFailureCode(refused(ROOM))).toBe("claude_conversation_runtime_no_room");
		expect(quickDispatchFailureCode(Object.assign(new Error("x"), { code: "lost" }))).toBe("lost");
		expect(quickDispatchFailureCode(new Error("x"))).toBe("quick_dispatch_failed");
	});
});
