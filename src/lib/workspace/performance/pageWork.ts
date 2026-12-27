import names from "../../../../cli/lib/page-work.json";
import { isRecord } from "@/lib/payloadGuards";

type Counts = typeof names.counts;
type Current = typeof names.current;
export interface PageWorkSnapshot {
	totals: Counts;
	current: Current;
	intervalMs: number;
	perMinute: Counts | null;
}

const MINUTE = 60_000;
const countNames = Object.keys(names.counts) as (keyof Counts)[];

/** Window-local, lifetime counters. Only the existing event-loop monitor
 * takes checkpoints. A producer never reads a clock or retains a sample. */
export class PageWork {
	readonly counts = { ...names.counts };
	readonly current = { ...names.current };
	private readonly history: { at: number; counts: Counts }[] = [];

	checkpoint(now: number) {
		const last = this.history[this.history.length - 1];
		if (last && now - last.at < 1000) return;
		this.history.push({ at: now, counts: { ...this.counts } });
		while (this.history[0].at < now - MINUTE) this.history.shift();
	}

	snapshot(now: number): PageWorkSnapshot {
		const totals = { ...this.counts };
		const current = { ...this.current };
		const start = this.history.find((point) => point.at >= now - MINUTE);
		if (!start || now <= start.at) {
			return { totals, current, intervalMs: 0, perMinute: null };
		}
		const intervalMs = now - start.at;
		const perMinute = { ...names.counts };
		for (const key of countNames) {
			perMinute[key] =
				((totals[key] - start.counts[key]) * MINUTE) / intervalMs;
		}
		return { totals, current, intervalMs, perMinute };
	}
}

export const pageWork = new PageWork();

const reads = new Map(
	countNames
		.filter((name) => name.startsWith("read."))
		.map((name) => [name.slice(5), name]),
);

export function notePageRead(operation: string) {
	const key = reads.get(operation);
	if (key) pageWork.counts[key]++;
}

function projectNumbers<K extends string>(
	template: Record<K, number>,
	value: unknown,
	integer = true,
): Record<K, number> | undefined {
	if (!isRecord(value)) return;
	const result = { ...template };
	for (const key of Object.keys(template) as K[]) {
		const n = value[key];
		if (
			typeof n !== "number" ||
			!Number.isFinite(n) ||
			n < 0 ||
			(integer && !Number.isSafeInteger(n))
		)
			return;
		result[key] = n;
	}
	return result;
}

/** Only fixed fields may leave a secondary window. An older or incomplete
 * sample still contributes its input timings. */
export function parsePageWork(value: unknown): PageWorkSnapshot | undefined {
	if (!isRecord(value)) return;
	const { intervalMs } = value;
	if (
		typeof intervalMs !== "number" ||
		!(intervalMs >= 0 && intervalMs <= MINUTE)
	)
		return;
	const totals = projectNumbers(names.counts, value.totals);
	const current = projectNumbers(names.current, value.current);
	const perMinute = intervalMs
		? projectNumbers(names.counts, value.perMinute, false)
		: null;
	if (!totals || !current || perMinute === undefined) return;
	return { totals, current, intervalMs, perMinute };
}
