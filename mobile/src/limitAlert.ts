/**
 * The words of an alert about agents stopped at a usage limit. The computer
 * sends facts, and the notification service extension says them when no screen
 * runs (`limit_alert.rs`), so it gets the sentences and the clock from here.
 * The sentences are the desktop's (`limitNoticeMessage`).
 */

import { CLOCK, DATE_CLOCK, WEEKDAY_CLOCK } from "@/lib/ui/clockMoment";
import { currentLanguage, t } from "./i18n";

/** Rust `ClockCopy`: how this phone's screens write a moment
 * (`momentLabelIn`), as patterns with a slot for each part. */
interface ClockCopy {
	/** A moment today. */
	readonly time: string;
	/** One within a week. */
	readonly weekdayTime: string;
	/** Any other. */
	readonly dateTime: string;
	readonly am: string;
	readonly pm: string;
	/** From Sunday. */
	readonly weekdays: readonly string[];
	readonly months: readonly string[];
}

/** Rust `LimitCopy`. */
export interface LimitAlertCopy {
	readonly thisAccount: string;
	readonly stoppedOne: string;
	readonly unknownReset: string;
	readonly waitOne: string;
	readonly waitMany: string;
	readonly resumeOne: string;
	readonly resumeMany: string;
	readonly mixedOne: string;
	readonly mixedMany: string;
	readonly fiveHourLimit: string;
	readonly weeklyLimit: string;
	readonly usageLimit: string;
	readonly thisModel: string;
	readonly modelLimited: string;
	readonly accountLimited: string;
	readonly clock: ClockCopy;
}

const SLOTS = new Set<Intl.DateTimeFormatPartTypes>([
	"month",
	"day",
	"weekday",
	"dayPeriod",
	"hour",
	"minute",
]);

function clockCopy(): ClockCopy {
	const parts = (options: Intl.DateTimeFormatOptions, ms: number) =>
		new Intl.DateTimeFormat(currentLanguage(), { ...options, timeZone: "UTC" }).formatToParts(ms);
	const pattern = (options: Intl.DateTimeFormatOptions) =>
		parts(options, 0).map(({ type, value }) => (SLOTS.has(type) ? `{${type}}` : value)).join("");
	const part = (type: Intl.DateTimeFormatPartTypes, options: Intl.DateTimeFormatOptions, ms: number) =>
		parts(options, ms).find((each) => each.type === type)?.value ?? "";
	return {
		time: pattern(CLOCK),
		weekdayTime: pattern(WEEKDAY_CLOCK),
		dateTime: pattern(DATE_CLOCK),
		am: part("dayPeriod", CLOCK, Date.UTC(2026, 1, 1, 9)),
		pm: part("dayPeriod", CLOCK, Date.UTC(2026, 1, 1, 21)),
		// 1 February 2026 is a Sunday.
		weekdays: Array.from({ length: 7 }, (_, day) => part("weekday", WEEKDAY_CLOCK, Date.UTC(2026, 1, 1 + day))),
		months: Array.from({ length: 12 }, (_, month) => part("month", DATE_CLOCK, Date.UTC(2026, month, 1))),
	};
}

export function limitAlertCopy(): LimitAlertCopy {
	return {
		thisAccount: t("notifications.push.limit.thisAccount"),
		stoppedOne: t("notifications.push.limit.stoppedOne"),
		unknownReset: t("notifications.push.limit.unknownReset"),
		waitOne: t("notifications.push.limit.waitOne"),
		waitMany: t("notifications.push.limit.waitMany"),
		resumeOne: t("notifications.push.limit.resumeOne"),
		resumeMany: t("notifications.push.limit.resumeMany"),
		mixedOne: t("notifications.push.limit.mixedOne"),
		mixedMany: t("notifications.push.limit.mixedMany"),
		fiveHourLimit: t("notifications.push.limit.fiveHourLimit"),
		weeklyLimit: t("notifications.push.limit.weeklyLimit"),
		usageLimit: t("notifications.push.limit.usageLimit"),
		thisModel: t("notifications.push.limit.thisModel"),
		modelLimited: t("notifications.push.limit.modelLimited"),
		accountLimited: t("notifications.push.limit.accountLimited"),
		clock: clockCopy(),
	};
}
