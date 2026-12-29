import {
	useScheduleAgent,
	useScheduleTemplateLabels,
} from "@/components/automations/useScheduleAgent";
import { FilePath } from "@/components/common/FilePath";
import { Button } from "@/components/ui/button";
import { accountProviders } from "@/lib/agents/providers";
import {
	type AutomationSchedule,
	automaticPauseText,
	lastBlocker,
} from "@/lib/automations/scheduleContract";
import { automaticPause, type ScheduleNote } from "@/lib/automations/scheduleNotes";
import { t } from "@/lib/i18n";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import { CHAT_QUIET_ACTION } from "@/lib/ui/chatQuietAction";
import { formatRelativeAge } from "@/lib/ui/relativeAge";
import { visiblePath } from "@/lib/ui/visibleText";

/** The list row is itself a button. Only the editor and run detail offer links. */
export function ScheduleAccounts({
	reason,
	profileId,
	providerId,
	projectId,
}: {
	reason?: string;
	profileId: string;
	providerId?: string;
	projectId?: string;
}) {
	if (reason === "project_accounts") {
		return (
			<Button
				type="button"
				size="xs"
				variant="outline"
				wrap
				className={CHAT_QUIET_ACTION}
				onClick={() =>
					openSettingsPage("agents", {
						server: profileId,
						...(projectId ? { projectAccountsProject: projectId } : {}),
					})
				}
			>
				{t("settings.projectAccounts.link")}
			</Button>
		);
	}
	if (reason !== "sign_in" && reason !== "usage_limit") return null;
	const provider = accountProviders().find((id) => id === providerId);
	return (
		<Button
			size="xs"
			variant="link"
			wrap
			onClick={() => openSettingsPage("accounts", { server: profileId, provider })}
		>
			{t("agents.chat.recovery.manageAccounts")}
		</Button>
	);
}

function PausedByDure({
	reason,
	atMs,
	row,
	account,
	project,
}: {
	reason: string;
	atMs: number;
	row?: boolean;
	account?: string;
	project?: string;
}) {
	const time = formatRelativeAge(atMs);
	if (!row) return automaticPauseText(reason, time, { account, project });
	const last = lastBlocker(reason);
	return (
		<>
			<span className="text-status-warn">{t("automations.autoPause.row", { time })}</span>
			{last && ` · ${last}`}
		</>
	);
}

/** Whether a schedule runs, waits for the person's answer about a folder, or
 *  is paused, and which agent one that sends its prompt to an agent that
 *  exists sends it to. */
export function ScheduleStatus({
	schedule,
	profileId,
	note = automaticPause(schedule),
	row,
}: {
	schedule: AutomationSchedule;
	/** In a list, where an automatic pause takes one line. */
	row?: boolean;
	/** The backend that keeps the schedule. */
	profileId: string;
	note?: ScheduleNote;
}) {
	const { name: agent } = useScheduleAgent(
		schedule.agentPrompt?.agentId,
		profileId,
	);
	const { account: templateAccount, project: templateProject } =
		useScheduleTemplateLabels(schedule);
	if (note?.kind === "waits" || (!schedule.enabled && note?.kind === "automatic"))
		return (
			<span className="wrap-anywhere whitespace-normal">
				{note.kind === "automatic" && (
					<PausedByDure
						{...note}
						row={row}
						account={templateAccount}
						project={templateProject}
					/>
				)}
				{note.folder && (
					<span className="block">
						<span className="text-status-warn">{t("automations.folderWaitsHere")}</span>{" "}
						<FilePath path={visiblePath(note.folder)} />
					</span>
				)}
			</span>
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
