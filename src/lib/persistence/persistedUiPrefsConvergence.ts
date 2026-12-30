import { FIRST_START_HINTS, seenFirstStartHints } from "@/lib/onboarding/firstStartHistory";
import { DURABLE_FIELD_MISSING, type DurableFieldConvergence } from "@/lib/persistence/durableWriteCoordinator";
import type { PersistedAppState } from "@/lib/persistence/persistedAppState";
import type { UiPrefs } from "@/lib/settings/uiPrefs";

/** A concurrent preference write cannot bring a retired invitation back. */
export function keepSeenHints(merge: DurableFieldConvergence<UiPrefs>): DurableFieldConvergence<UiPrefs> {
	return (base, local, remote) => {
		const merged = merge(base, local, remote);
		if (merged === DURABLE_FIELD_MISSING) return merged;
		const present = [base, local, remote].filter((value): value is UiPrefs => typeof value !== "symbol");
		if (!present.some((value) => value.firstStartHintsSeen !== undefined)) return merged;
		const seen = new Set(present.flatMap(seenFirstStartHints));
		return { ...merged, firstStartHintsSeen: FIRST_START_HINTS.filter((id) => seen.has(id)) };
	};
}

type Preferences = Pick<PersistedAppState, "uiPrefs" | "defaultProviderUpgrade">;

export function keepChosenDefaultProvider(
	fields: Preferences,
	base: Preferences | undefined,
	local: Preferences,
	remote: Preferences,
) {
	// A choice in another window, including reselecting Auto, wins over
	// the upgrade finishing in this one. Preserve the other preferences.
	if (base?.defaultProviderUpgrade === "pending") {
		const chosen = [local, remote].find((side) => side.defaultProviderUpgrade === undefined);
		if (chosen && [local, remote].some((side) => side.defaultProviderUpgrade === "moved")) {
			fields.defaultProviderUpgrade = undefined;
			fields.uiPrefs = { ...fields.uiPrefs, defaultProvider: chosen.uiPrefs.defaultProvider };
		}
	}
}
