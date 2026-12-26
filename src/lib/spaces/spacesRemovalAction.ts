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
