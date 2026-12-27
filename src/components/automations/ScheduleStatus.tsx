import { useScheduleAgent } from "@/components/automations/useScheduleAgent";
import { FilePath } from "@/components/common/FilePath";
import type { AutomationSchedule } from "@/lib/automations/scheduleContract";
import type { ScheduleNote } from "@/lib/automations/scheduleNotes";
import { t } from "@/lib/i18n";
import { visiblePath } from "@/lib/ui/visibleText";

/** Whether a schedule runs, waits for the person's answer about a folder, or
 *  is paused, and which agent one that sends its prompt to an agent that
 *  exists sends it to. */
export function ScheduleStatus({
	schedule,
	profileId,
	note,
}: {
	schedule: Pick<AutomationSchedule, "enabled" | "agentPrompt">;
	/** The backend that keeps the schedule. */
	profileId: string;
	note?: ScheduleNote;
}) {
	const { name: agent } = useScheduleAgent(
		schedule.agentPrompt?.agentId,
		profileId,
	);
	if (note?.kind === "waits")
		return (
			<>
				<span className="text-status-warn">{t("automations.folderWaitsHere")}</span>{" "}
				<FilePath path={visiblePath(note.folder)} />
			</>
		);
	// What ended names the agent itself.
	if (!schedule.enabled && note?.kind === "agent_gone" && agent !== undefined)
		return t("automations.pausedAgentGone", { name: agent });
	const status = schedule.enabled
		? t("automations.active")
		: t(
				note?.kind === "not_trusted"
					? "automations.pausedNotTrusted"
					: "automations.paused",
			);
	return agent === undefined
		? status
		: `${status} · ${t("automations.sendsTo", { name: agent })}`;
}
