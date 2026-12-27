import { t } from "@/lib/i18n";

/** The menu and its question's button describe the same frozen selection. A
 * mixed one is named by what leaves the list; the question adds what stops. */
export function paneRemovalLabel(count: number, terminals: number): string {
	if (count === 1)
		return terminals ? t("spaces.actions.endTerminal") : t("common.closePane");
	return terminals === count
		? t("spaces.actions.endTerminals", { n: count })
		: t("spaces.actions.closePanes", { n: count });
}

/** A single agent close only dismisses a view, so only a protected pin asks.
 * For mixed selections, describe both lifetimes in the same question. */
export function paneRemovalQuestion(
	count: number,
	terminals: number,
	agents: number,
	pinProtected = false,
): string | null {
	if (count === 1 && agents === 1 && !pinProtected) return null;
	const agentsContinue =
		agents > 0 &&
		(agents < count || pinProtected) &&
		t("spaces.actions.agentsContinue");
	const parts =
		terminals === count
			? [
					count === 1
						? t("spaces.actions.confirmEnd")
						: t("spaces.actions.confirmEndTerminals", { n: count }),
					t("spaces.actions.terminalWarning"),
				]
			: [
					count === 1
						? t("spaces.actions.confirmClose")
						: t("spaces.actions.confirmClosePanes", { n: count }),
					terminals === 1 && t("spaces.actions.terminalsStop.one"),
					terminals > 1 &&
						t("spaces.actions.terminalsStop.other", { n: terminals }),
					agentsContinue,
				];
	return parts.filter(Boolean).join(" ");
}
