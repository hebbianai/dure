import { t } from "@/lib/i18n";

/** The menu and confirmation describe the same frozen selection. */
export function paneRemovalLabel(count: number, terminals: number): string {
	const panes = count - terminals;
	if (count === 1)
		return terminals ? t("spaces.actions.endTerminal") : t("common.closePane");
	if (!terminals) return t("spaces.actions.closePanes", { n: panes });
	if (!panes) return t("spaces.actions.endTerminals", { n: terminals });
	return t("spaces.actions.closeMixed", { panes, terminals });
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
	const panes = count - terminals;
	const question =
		terminals === 0
			? count === 1
				? t("spaces.actions.confirmClose")
				: t("spaces.actions.confirmClosePanes", { n: panes })
			: panes
				? t("spaces.actions.confirmMixed", { panes, terminals })
				: terminals === 1
					? t("spaces.actions.confirmEnd")
					: t("spaces.actions.confirmEndTerminals", { n: terminals });
	return [
		question,
		terminals > 0 && t("spaces.actions.terminalWarning"),
		agents > 0 && (agents < count || pinProtected) && t("spaces.actions.agentsContinue"),
	]
		.filter(Boolean)
		.join(" ");
}
