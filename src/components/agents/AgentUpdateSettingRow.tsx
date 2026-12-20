import {
	useAgentUpdateAutomaticSwitch,
	useAgentUpdateRun,
	useInstalledDureVersion,
	useOlderAgents,
} from "@/components/agents/useAgentUpdate";
import { SettingRow } from "@/components/settings/SettingsSection";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { agentUpdateCounts } from "@/lib/agents/agentUpdate";
import {
	isAgentUpdateRunning,
	openAgentUpdate,
} from "@/lib/agents/agentUpdateRun";
import { agentUpdateProgressText } from "@/lib/agents/agentUpdateText";
import { t } from "@/lib/i18n";

/** Settings' way to "Update agents", while some agent runs an older Dure or
 * a run goes on: how far it is, and the list; once a run updated every
 * agent, that they all run this Dure. The run lives in the main window, so
 * only that window shows this. */
export function AgentUpdateSettingRow() {
	const run = useAgentUpdateRun();
	const older = useOlderAgents();
	const version = useInstalledDureVersion();
	const running = isAgentUpdateRunning(run);
	const done =
		!running &&
		older.length === 0 &&
		run.rows.length > 0 &&
		run.rows.every((row) => row.state.kind === "updated");
	if (version === null || (!running && older.length === 0 && !done))
		return null;
	const stopped = run.rows.find((row) => row.agentId === run.stoppedAt);
	const desc =
		stopped?.state.kind === "start_failed"
			? t("agents.update.settings.stopped", { name: stopped.name, version })
			: done
				? t("agents.update.settings.done", { version })
				: running
					? agentUpdateProgressText(
							agentUpdateCounts(run.rows.map((row) => row.state)),
						)
					: older.length === 1
						? t("agents.update.cardTitleOne")
						: t("agents.update.cardTitleMany", { count: older.length });
	return (
		<SettingRow
			title={t("agents.update.settings.title")}
			desc={desc}
			align="center"
		>
			<Button type="button" variant="outline" onClick={openAgentUpdate}>
				{running || done ? t("agents.update.show") : t("agents.update.open")}
			</Button>
		</SettingRow>
	);
}

/** "Update agents after each update", off until the person turns it on.
 * The run it starts lives in the main window, so only that window shows it. */
export function AgentUpdateAutomaticRow() {
	const automatic = useAgentUpdateAutomaticSwitch();
	return (
		<SettingRow
			title={t("agents.update.auto.title")}
			desc={
				automatic.unsupported
					? t("agents.update.auto.needsBackend")
					: t("agents.update.auto.desc")
			}
		>
			<Switch
				checked={automatic.checked}
				disabled={automatic.disabled}
				onCheckedChange={automatic.onCheckedChange}
				aria-label={t("agents.update.auto.title")}
			/>
		</SettingRow>
	);
}
