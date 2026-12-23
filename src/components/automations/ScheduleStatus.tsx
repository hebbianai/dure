import { FilePath } from "@/components/common/FilePath";
import type { ScheduleFolderNote } from "@/lib/automations/scheduleFolders";
import { t } from "@/lib/i18n";
import { visiblePath } from "@/lib/ui/visibleText";

/** Whether a schedule runs, waits for the person's answer about a folder, or
 *  is paused. */
export function ScheduleStatus({ enabled, note }: { enabled: boolean; note?: ScheduleFolderNote }) {
	if (note?.kind === "waits")
		return (
			<>
				<span className="text-status-warn">{t("automations.folderWaitsHere")}</span>{" "}
				<FilePath path={visiblePath(note.folder)} />
			</>
		);
	if (enabled) return t("automations.active");
	return t(note ? "automations.pausedNotTrusted" : "automations.paused");
}
