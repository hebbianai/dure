/** Tabs shown in the right side's tab bar of a Work conversation (#2651). */
export type WorkSideHeaderTab = "work" | "team" | "files" | "terminal" | "about";

/** Views the right side can display, including on-demand change review opened
 * from the conversation's Review changes action. */
export type WorkSideTab = WorkSideHeaderTab | "review";

/** All tabs shown in the right side's tab bar in canonical order, used to
 * validate remembered selections across reloads. */
export const WORK_SIDE_TABS: readonly WorkSideHeaderTab[] = [
	"work",
	"team",
	"files",
	"terminal",
	"about",
];

/** Offer only the header tabs this conversation shows. */
export function workSideTabs({
	hasWork = true,
	hasTeam,
	hasFiles = true,
	hasTerminal = false,
}: {
	hasWork?: boolean;
	hasTeam: boolean;
	hasFiles?: boolean;
	hasTerminal?: boolean;
}): readonly WorkSideHeaderTab[] {
	return WORK_SIDE_TABS.filter(
		(tab) =>
			(tab !== "work" || hasWork) &&
			(tab !== "team" || hasTeam) &&
			(tab !== "files" || hasFiles) &&
			(tab !== "terminal" || hasTerminal),
	);
}

/** Primary tabs shown directly in the right side's tab strip. Personal Shell
 * stays in the overflow menu so Model, Effort, Account, Stop/Resume, and Branch
 * remain immediately reachable in Details (#4646). */
export function isWorkSideRowTab(tab: WorkSideHeaderTab): boolean {
	return tab !== "terminal";
}

/** Resolves a remembered tab against what this agent offers, falling back to
 * the first available tab when the remembered tab does not apply. */
export function resolveWorkSideTab(
	remembered: WorkSideTab,
	available: readonly WorkSideHeaderTab[],
): WorkSideHeaderTab {
	return available.includes(remembered as WorkSideHeaderTab)
		? (remembered as WorkSideHeaderTab)
		: (available[0] ?? "work");
}

/** Keyboard navigation within the right side's tablist. */
export function stepWorkSideTab(
	current: WorkSideHeaderTab,
	available: readonly WorkSideHeaderTab[],
	key: string,
): WorkSideHeaderTab | undefined {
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
