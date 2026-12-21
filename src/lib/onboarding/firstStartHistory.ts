export const FIRST_START_HINTS = ["new", "reply", "phone"] as const;
export type FirstStartHint = (typeof FIRST_START_HINTS)[number];

interface FirstStartHintPrefs {
	firstStartHintsSeen?: unknown;
	onboardingDismissed?: boolean;
}

/** A missing field after a downgrade respects the old dismissal. */
export function seenFirstStartHints(
	prefs: FirstStartHintPrefs,
): FirstStartHint[] {
	if (prefs.firstStartHintsSeen === undefined)
		return prefs.onboardingDismissed ? [...FIRST_START_HINTS] : [];
	const values = Array.isArray(prefs.firstStartHintsSeen)
		? prefs.firstStartHintsSeen
		: [];
	return FIRST_START_HINTS.filter((id) => values.includes(id));
}

/** Only presentation history is kept; no agent/message/phone facts live here. */
export function retireFirstStartHints(
	prefs: FirstStartHintPrefs,
	ids: readonly FirstStartHint[],
) {
	const seen = seenFirstStartHints(prefs);
	return {
		firstStartHintsSeen: FIRST_START_HINTS.filter(
			(id) => seen.includes(id) || ids.includes(id),
		),
		// A client that drops the new field must not bring the cards back.
		onboardingDismissed: prefs.onboardingDismissed === true || ids.length > 0,
	};
}
