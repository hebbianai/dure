/** Tabs shown in the right side of a Work conversation (#2651). */
export type WorkSideTab = "work" | "team" | "files" | "review" | "about";

/** All tabs supported by the right side in canonical order, used to validate
 * remembered selections across reloads. */
export const WORK_SIDE_TABS: readonly WorkSideTab[] = [
	"work",
	"team",
	"files",
	"review",
	"about",
];

/** Offer only the views this conversation can open. */
export function workSideTabs({
	hasTeam,
	hasReview = false,
}: {
	hasTeam: boolean;
	hasReview?: boolean;
}): readonly WorkSideTab[] {
	return WORK_SIDE_TABS.filter(
		(tab) => (tab !== "team" || hasTeam) && (tab !== "review" || hasReview),
	);
}

/** Resolves a remembered tab against what this agent offers, falling back to
 * the first available tab when the remembered tab does not apply. */
export function resolveWorkSideTab(
	remembered: WorkSideTab,
	available: readonly WorkSideTab[],
): WorkSideTab {
	return available.includes(remembered)
		? remembered
		: (available[0] ?? "work");
}

/** Keyboard navigation within the right side's tablist. */
export function stepWorkSideTab(
	current: WorkSideTab,
	available: readonly WorkSideTab[],
	key: string,
): WorkSideTab | undefined {
	if (available.length === 0) return undefined;
	const index = available.indexOf(current);
	if (index < 0) return available[0];
	switch (key) {
		case "ArrowRight":
			return available[(index + 1) % available.length];
		case "ArrowLeft":
			return available[(index - 1 + available.length) % available.length];
		case "Home":
			return available[0];
		case "End":
			return available[available.length - 1];
		default:
			return undefined;
	}
}
