import { isDecimalU64 } from "@/lib/decimalString";
import type { HmuxAgentProgress } from "@/lib/ipc/hmuxContracts";
import { isRecord, safeOpaqueId } from "@/lib/payloadGuards";

/** Optional observations from newer Hosts must not invalidate older lifecycle data. */
export function parseAgentProgress(
	value: unknown,
): HmuxAgentProgress | undefined {
	if (!isRecord(value) || !isRecord(value.report)) return undefined;
	const r = value.report;
	if (
		!safeOpaqueId(r.source_id) ||
		!isDecimalU64(r.sequence, { nonZero: true }) ||
		!["thinking", "tool_running", "waiting"].includes(String(r.phase)) ||
		!(r.turn_id === null || safeOpaqueId(r.turn_id)) ||
		!Array.isArray(r.message_turns) ||
		r.message_turns.length > 32 ||
		!r.message_turns.every(
			(m) =>
				isRecord(m) &&
				safeOpaqueId(m.delivery_receipt_id) &&
				safeOpaqueId(m.turn_id),
		) ||
		!isDecimalU64(value.last_activity_unix_ms) ||
		!isDecimalU64(value.quiet_threshold_ms, { nonZero: true }) ||
		typeof value.progress_unconfirmed !== "boolean"
	)
		return undefined;
	return value as unknown as HmuxAgentProgress;
}
