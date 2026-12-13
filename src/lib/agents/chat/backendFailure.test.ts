import { describe, expect, it } from "vitest";
import {
	backendFailureCause,
	backendFailureOver,
} from "@/lib/agents/chat/backendFailure";

describe("backendFailureCause", () => {
	it("tells a backend the app could not reach from one that is older, and from everything else", () => {
		for (const code of [
			"backend_reconcile_cli_bootstrap_failed",
			"backend_reconcile_failed",
			"backend_transport_startup_unavailable",
			"backend_transport_queue_timeout",
		]) {
			expect(backendFailureCause(code), code).toBe("unreachable");
		}
		for (const code of [
			"backend_transport_capability_missing",
			"backend_transport_profile_capability_missing",
			"backend_operation_unsupported",
		]) {
			expect(backendFailureCause(code), code).toBe("older");
		}
		for (const code of [
			// Can follow a request that was written: the answer was lost, or
			// the recovery that followed it did not finish.
			"backend_transport_timeout",
			"backend_transport_eof",
			"backend_transport_unavailable",
			"backend_transport_recovery_timeout",
			"backend_transport_recovery_unavailable",
			"backend_request_deadline_exceeded",
			// The backend answered and refused.
			"backend_busy",
			"backend_transport_authority_changed",
			"hmux_agent_prompt_refused",
			"hmux_capability_missing",
		]) {
			expect(backendFailureCause(code), code).toBeUndefined();
		}
	});
});

describe("backendFailureOver", () => {
	const older = {
		profileId: "local",
		version: "0.2.99",
		appVersion: "0.2.116",
	};

	it("ends an unreachable backend's failure once it answered since, unless it is older than this app", () => {
		expect(backendFailureOver("unreachable", { answeredSince: false })).toBe(
			false,
		);
		expect(backendFailureOver("unreachable", { answeredSince: true })).toBe(
			true,
		);
		expect(
			backendFailureOver("unreachable", { answeredSince: true, older }),
		).toBe(false);
	});

	it("never ends an older backend's failure on its answers", () => {
		expect(backendFailureOver("older", { answeredSince: true })).toBe(false);
	});
});
