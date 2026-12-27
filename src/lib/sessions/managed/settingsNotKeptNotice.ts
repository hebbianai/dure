import { t } from "@/lib/i18n";
import { showToast } from "@/lib/toast";

/** Long enough to read two sentences nobody waits for. */
const NOTICE_MS = 10_000;

/** Says that a restart over SSH could not keep the model and effort of the
 * agent `name`: the server's Hmux is older than the command that reads them
 * (#4526). */
export function noticeSettingsNotKept(
	receipt: { settingsNotKept?: true },
	name: string,
): void {
	if (receipt.settingsNotKept)
		showToast(t("agents.restart.settingsNotKept", { name }), { ms: NOTICE_MS });
}
