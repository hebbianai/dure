import { t } from "@/lib/i18n";
import { showToast } from "@/lib/toast";

/** Long enough to read two sentences nobody waits for. */
const NOTICE_MS = 10_000;

/** Says that the model and effort of the agent `name` may be lost after a
 * start over SSH: the server's Hmux has no command that reads them (#4526).
 * Some agent programs restore them by themselves. */
export function noticeSettingsNotKept(
	receipt: { settingsNotKept?: true },
	name: string,
): void {
	if (receipt.settingsNotKept)
		showToast(t("agents.restart.settingsNotKept", { name }), { ms: NOTICE_MS });
}
