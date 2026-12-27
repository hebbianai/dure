import { t } from "@/lib/i18n";
import { showToast } from "@/lib/toast";

/** Long enough to read a sentence about an agent that just restarted. */
const NOTICE_MS = 10_000;

/** Says that a restart over SSH could not keep the agent's model and effort:
 * the server's Hmux is older than the command that reads them (#4526). */
export function noticeSettingsNotKept(receipt: {
	settingsNotKept?: true;
}): void {
	if (receipt.settingsNotKept)
		showToast(t("agents.restart.settingsNotKept"), { ms: NOTICE_MS });
}
