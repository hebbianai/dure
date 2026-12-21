import type { AccountLoginUsage } from "@/lib/ipc";

/** A limit window by its share used and its reset, in epoch seconds. */
interface FixtureWindow {
	usedPercent: number;
	resetsAt: number | null;
}

interface FixtureLoginUsage {
	/** When the reading behind the 5-hour and weekly windows was captured. */
	capturedAt: number | null;
	fiveHour?: FixtureWindow | null;
	weekly?: FixtureWindow | null;
	modelWeekly?: (FixtureWindow & { model: string })[];
	otherWindows?: (FixtureWindow & { name: string })[];
	resetWindows?: {
		kind: "fiveHour" | "weekly" | "modelWeekly" | "other";
		name?: string;
		resetAt: number;
	}[];
	lastCheck?: { checkedAt: number; error: string | null } | null;
}

const ms = (seconds: number | null) => (seconds === null ? null : seconds * 1000);

/** One Claude account's limits as this computer's usage report serves them
 * (`claudeLogins`), in the shape the backend's reader serializes, from times
 * in epoch seconds. */
export function claudeLogin(
	credentialId: string | null,
	{
		capturedAt,
		fiveHour = null,
		weekly = null,
		modelWeekly = [],
		otherWindows = [],
		resetWindows = [],
		lastCheck = null,
	}: FixtureLoginUsage,
): AccountLoginUsage {
	const window = (value: FixtureWindow) => ({
		usedPercent: value.usedPercent,
		resetsAtMs: ms(value.resetsAt),
		capturedAtMs: ms(capturedAt),
	});
	return {
		credentialId,
		usage: {
			capturedAtMs: ms(capturedAt),
			fiveHour: fiveHour && window(fiveHour),
			weekly: weekly && window(weekly),
			modelWeekly: modelWeekly.map((entry) => ({
				model: entry.model,
				...window(entry),
			})),
			otherWindows: otherWindows.map((entry) => ({
				name: entry.name,
				...window(entry),
			})),
			groupWindows: [],
			resetWindows: resetWindows.map((reset) => ({
				kind: reset.kind,
				...(reset.name === undefined ? {} : { name: reset.name }),
				resetAtMs: reset.resetAt * 1000,
				capturedAtMs: ms(capturedAt),
			})),
			credits: null,
			usageResetsAvailable: null,
			lastCheck: lastCheck && {
				checkedAtMs: lastCheck.checkedAt * 1000,
				error: lastCheck.error,
			},
			lastRenewal: null,
		},
	};
}
