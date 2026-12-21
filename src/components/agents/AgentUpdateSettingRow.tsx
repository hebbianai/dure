import {
	useAgentUpdateAutomaticSwitch,
	useAgentUpdateRun,
	useOlderAgents,
	useUncheckedServers,
} from "@/components/agents/useAgentUpdate";
import { UncheckedServers } from "@/components/agents/AgentUpdateServers";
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
import { openSettingsPage } from "@/lib/settings/settingsBus";

/** Settings' way to "Update agents", while some agent runs an older Dure or
 * a run goes on: how far it is, and the list; once a run updated every
 * agent, that they are up to date. A server with agents that wasn't checked
 * gets a line of its own: once the run is done, it is the only line, beside
 * "Agents elsewhere are up to date.", and Show opens Settings › Backends,
 * which says why; otherwise Show opens the list, which names it too. The run
 * lives in the main window, so only that window shows this. */
export function AgentUpdateSettingRow() {
	const run = useAgentUpdateRun();
	const older = useOlderAgents();
	const unchecked = useUncheckedServers();
	const running = isAgentUpdateRunning(run);
	const done =
		!running &&
		older.length === 0 &&
		run.rows.length > 0 &&
		run.rows.every((row) => row.state.kind === "updated");
	if (!running && older.length === 0 && !done) return null;
	const stopped = run.rows.find((row) => row.agentId === run.stoppedAt);
	const backends = done && unchecked.length > 0;
	const line =
		stopped?.state.kind === "start_failed"
			? t("agents.update.settings.stopped", {
					name: stopped.name,
					version: stopped.toVersion,
				})
			: done
				? t("agents.update.settings.done")
				: running
					? agentUpdateProgressText(
							agentUpdateCounts(run.rows.map((row) => row.state)),
						)
					: older.length === 1
						? t("agents.update.cardTitleOne")
						: t("agents.update.cardTitleMany", { count: older.length });
	// No line may claim every agent while a server with agents wasn't checked.
	const desc =
		unchecked.length === 0 ? (
			line
		) : backends ? (
			<>
				<UncheckedServers names={unchecked} />{" "}
				{t("agents.update.settings.elsewhereDone")}
			</>
		) : (
			<>
				<span className="block">{line}</span>
				<span className="block">
					<UncheckedServers names={unchecked} />
				</span>
			</>
		);
	return (
		<SettingRow
			title={t("agents.update.settings.title")}
			desc={desc}
			align="center"
		>
			<Button
				type="button"
				variant="outline"
				onClick={
					backends ? () => openSettingsPage("backends") : openAgentUpdate
				}
			>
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
