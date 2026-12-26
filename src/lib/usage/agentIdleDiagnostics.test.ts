import { expect, it } from "vitest";
import { t } from "@/lib/i18n";
import { compactDuration } from "@/lib/ui/moment";
import {
	idleObservationReason,
	idleObservationState,
	observedIdleDuration,
} from "./agentIdleDiagnostics";

it("keeps unknown idle duration distinct from observed zero", () => {
	expect(observedIdleDuration(null)).toBe(t("common.unknown"));
	expect(observedIdleDuration(0)).toBe(compactDuration([[0, "second"]]));
	expect(observedIdleDuration(86_400_000)).toBe(compactDuration([[1, "day"]]));
	expect(observedIdleDuration(90_000_000)).toBe(compactDuration([[1, "day"], [1, "hour"]]));
	expect(observedIdleDuration(5_400_000)).toBe(compactDuration([[1, "hour"], [30, "minute"]]));
});
it("does not promote a request or unknown state to completed hibernation", () => {
	expect(idleObservationState("hibernate_requested")).toBe(
		t("usage.cleanup.requested"),
	);
	expect(idleObservationState("new_state")).toBe(t("common.unknown"));
	expect(idleObservationReason("runtime_idle_kept_awake")).toBe(
		t("usage.cleanup.keptAwake"),
	);
	expect(idleObservationReason("runtime_idle_waits_for_child")).toBe(
		t("usage.cleanup.waitsForChild"),
	);
	expect(idleObservationReason("runtime_idle_records_unreadable")).toBe(
		t("usage.cleanup.recordsUnreadable"),
	);
	expect(idleObservationReason("runtime_idle_command_running")).toBe(
		t("usage.cleanup.commandRunning"),
	);
	expect(idleObservationReason("new_reason")).toBe(
		t("usage.cleanup.otherReason"),
	);
});
