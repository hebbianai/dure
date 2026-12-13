import { describe, expect, it } from "vitest";
import {
	backendFailureCause,
	backendFailureOver,
} from "@/lib/agents/chat/backendFailure";

describe("backendFailureCause", () => {
	it("tells a backend that did not answer from one that is older, and from everything else", () => {
		for (const code of [
			"backend_reconcile_cli_bootstrap_failed",
			"backend_reconcile_failed",
			"backend_transport_unavailable",
			"backend_transport_startup_unavailable",
			"backend_transport_recovery_timeout",
			"backend_busy",
		]) {
			expect(backendFailureCause(code), code).toBe("unanswered");
		}
		for (const code of [
			"backend_transport_capability_missing",
			"backend_transport_profile_capability_missing",
			"backend_operation_unsupported",
		]) {
			expect(backendFailureCause(code), code).toBe("older");
		}
		for (const code of [
			// The answer was lost after sending: it may have been done.
			"backend_transport_timeout",
			"backend_transport_eof",
			"backend_request_deadline_exceeded",
			// The backend answered and refused.
			"backend_transport_authority_changed",
			"hmux_agent_prompt_refused",
			"hmux_capability_missing",
		]) {
			expect(backendFailureCause(code), code).toBeUndefined();
		}
	});
});

describe("backendFailureOver", () => {
	it("ends once the backend answered since, unless it is older than this app", () => {
		const older = { profileId: "local", version: "0.2.99", appVersion: "0.2.116" };
		expect(backendFailureOver({ answeredSince: false })).toBe(false);
		expect(backendFailureOver({ answeredSince: true })).toBe(true);
		expect(backendFailureOver({ answeredSince: true, older })).toBe(false);
	});
});
