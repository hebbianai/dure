import type { AgentToolingEnvironmentSnapshot } from "@/lib/agents/agentToolingEnvironment";
import {
	probeAgentToolingEnvironment,
	resolveAgentToolingCommand,
} from "@/lib/agents/agentToolingEnvironment";
import { runShell } from "@/lib/ipc/process";
import { refreshCommandsOf } from "@/lib/agents/agentEnvironment";
import {
	deriveAgentToolingGuidance,
	type AgentToolingGuidance,
	type AgentToolingGuidanceAction,
} from "@/lib/agents/agentToolingGuidance";
import type { DeferredText } from "@/lib/i18n";
import { installDureCli } from "@/lib/ipc/system";
import {
	clearMaintenanceLaneInterval,
	setMaintenanceLaneInterval,
} from "@/lib/scheduling/maintenanceLaneInterval";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import {
	clearUpdateNotice,
	upsertUpdateNotice,
} from "@/lib/updates/updateNotice";

const AGENT_TOOLING_UPDATE_SOURCE_REF = "dure.agent-tooling";

export interface AgentToolingUpdateNoticeDependencies {
	installCli?: typeof installDureCli;
	openSettings?: typeof openSettingsPage;
	probeEnvironment?: typeof probeAgentToolingEnvironment;
	runCommand?: typeof runShell;
}

const INTEGRATION_PROVIDER_TITLES: Record<"claude" | "codex", string> = {
	claude: "Claude",
	codex: "Codex",
};

function joinDeferred(
	parts: readonly DeferredText[],
	separator: string,
): DeferredText {
	return parts.flatMap((part, index) =>
		index === 0 ? [part] : [separator, part],
	);
}

function actionReference(action: AgentToolingGuidanceAction): DeferredText {
	if (action.target === "cli") return "Dure CLI";
	if (action.target === "integration") {
		return [
			{ key: "settings.agentTooling.orchestrationIntegration" },
			` · ${INTEGRATION_PROVIDER_TITLES[action.detail.provider]}`,
		];
	}
	if (action.target === "skills") return { key: "settings.agentTooling.skills" };
	return action.dependency.label;
}

function actionRevision(
	action: AgentToolingGuidanceAction,
	snapshot: AgentToolingEnvironmentSnapshot,
): string {
	if (action.target === "cli") {
		return JSON.stringify([
			action.operation,
			snapshot.cliInstallStatus?.installed?.version ?? "missing",
			snapshot.cliInstallStatus?.installed?.digest ?? "missing",
			snapshot.cliInstallStatus?.installed?.installRoot ?? "missing",
			snapshot.cliInstallStatus?.installed?.executablePath ?? "missing",
			snapshot.cliInstallStatus?.available.version ?? "unknown",
			snapshot.cliInstallStatus?.available.digest ?? "unknown",
			snapshot.cliInstallStatus?.available.installRoot ?? "unknown",
			snapshot.cliInstallStatus?.available.executablePath ?? "unknown",
		]);
	}
	if (action.target === "integration") {
		return JSON.stringify([
			action.operation,
			action.detail.provider,
			action.detail.status,
			action.detail.installRootRef ?? "unknown",
			action.detail.version ?? "unknown",
			action.detail.digest ?? "unknown",
			action.detail.channel ?? "unknown",
			action.detail.transportRef ?? "unknown",
			[...(action.detail.capabilities ?? [])].sort(),
			action.detail.refreshCommand ?? "manual",
		]);
	}
	if (action.target === "skills") {
		return JSON.stringify([action.operation, action.command]);
	}
	return JSON.stringify([
		action.operation,
		action.dependency.id,
		action.dependency.fixCommand,
	]);
}

function actionDetails(
	action: AgentToolingGuidanceAction,
	snapshot: AgentToolingEnvironmentSnapshot,
): DeferredText {
	if (action.target === "cli") {
		const installed = snapshot.cliInstallStatus?.installed;
		const available = snapshot.cliInstallStatus?.available;
		return [
			installed
				? `${installed.version} · ${installed.digest} · ${installed.installRoot}`
				: { key: "common.notInstalled" },
			" → ",
			available
				? `${available.version} · ${available.digest} · ${available.installRoot}`
				: { key: "common.unverified" },
		];
	}
	if (action.target === "integration") {
		return joinDeferred(
			[
				actionReference(action),
				action.detail.installRoot,
				action.detail.installRootRef ?? "-",
				action.detail.version ?? "-",
				action.detail.digest ?? "-",
				action.detail.channel ?? "-",
				action.detail.transportRef ?? "-",
				action.detail.capabilities.join(", ") || "-",
			],
			" · ",
		);
	}
	if (action.target === "skills") {
		return [actionReference(action), ` · ${action.command}`];
	}
	return `${action.dependency.label} · ${action.dependency.id}`;
}

function guidanceTitle(guidance: AgentToolingGuidance): DeferredText {
	return {
		key:
			guidance.nextAction.operation === "update"
				? "common.agentToolingUpdateRequired"
				: "common.agentToolingInstallRequired",
	};
}

function guidanceImpact(action: AgentToolingGuidanceAction): DeferredText {
	return {
		key:
			action.target === "cli"
				? "updates.agentTooling.installDescription"
				: "updates.agentTooling.reviewInSettings",
	};
}

/** Bring up to date what needs no approval, then project what is left of the
 * doctor-owned lifecycle guidance without executing its command. */
export function projectAgentToolingUpdateNotice(
	snapshot: AgentToolingEnvironmentSnapshot,
	dependencies: AgentToolingUpdateNoticeDependencies = {},
): void | Promise<void> {
	const { runCommand } = dependencies;
	if (!runCommand || !nextRefreshCommand(snapshot, new Set())) {
		showAgentToolingUpdateNotice(snapshot, dependencies);
		return;
	}
	return refreshAgentTooling(snapshot, runCommand, dependencies).then(
		(refreshed) => showAgentToolingUpdateNotice(refreshed, dependencies),
	);
}

/** An outdated CLI comes first: its update is a person's choice, and the
 * refresh follows it. */
function nextRefreshCommand(
	{ observed, report }: AgentToolingEnvironmentSnapshot,
	attempted: ReadonlySet<string>,
): string | undefined {
	if (!observed || report.cliState !== "ok") return undefined;
	return refreshCommandsOf(report).find((command) => !attempted.has(command));
}

/** Runs each refresh once. One that fails leaves its notice and does not stop
 * the others. */
async function refreshAgentTooling(
	snapshot: AgentToolingEnvironmentSnapshot,
	runCommand: typeof runShell,
	{
		probeEnvironment = probeAgentToolingEnvironment,
	}: AgentToolingUpdateNoticeDependencies,
): Promise<AgentToolingEnvironmentSnapshot> {
	const attempted = new Set<string>();
	let latest = snapshot;
	for (;;) {
		const command = nextRefreshCommand(latest, attempted);
		if (!command) return latest;
		attempted.add(command);
		try {
			const { code } = await runCommand(
				resolveAgentToolingCommand(latest.cliInstallStatus, command),
			);
			if (code === 0) latest = await probeEnvironment();
		} catch {
			// The last snapshot still says what is left to do.
		}
	}
}

function showAgentToolingUpdateNotice(
	snapshot: AgentToolingEnvironmentSnapshot,
	dependencies: AgentToolingUpdateNoticeDependencies,
): void {
	if (!snapshot.observed) return;
	const guidance = deriveAgentToolingGuidance(snapshot.report);
	if (!guidance) {
		clearUpdateNotice(AGENT_TOOLING_UPDATE_SOURCE_REF);
		return;
	}
	const action = guidance.nextAction;
	const openSettings = dependencies.openSettings ?? openSettingsPage;
	const installCli = dependencies.installCli ?? installDureCli;
	const probeEnvironment =
		dependencies.probeEnvironment ?? probeAgentToolingEnvironment;
	const primaryAction =
		action.target === "cli"
			? {
					label: {
						key: action.operation === "update" ? "common.update" : "common.install",
					},
					progressLabel: {
						key:
							action.operation === "update"
								? "common.updating"
								: "common.installing",
					},
					completion: "retain" as const,
					run: async () => {
						await installCli();
						projectAgentToolingUpdateNotice(
							await probeEnvironment(),
							dependencies,
						);
					},
				}
			: {
					label: { key: "common.openSettings" },
					progressLabel: { key: "updates.agentTooling.openingSettings" },
					completion: "retain" as const,
					run: () => {
						openSettings("agentTooling");
					},
				};
	upsertUpdateNotice({
		sourceRef: AGENT_TOOLING_UPDATE_SOURCE_REF,
		revision: actionRevision(action, snapshot),
		title: guidanceTitle(guidance),
		description: joinDeferred(guidance.actions.map(actionReference), " · "),
		impact: guidanceImpact(action),
		details: actionDetails(action, snapshot),
		primaryAction,
	});
}

export function startAgentToolingUpdateChecks(): () => void {
	let disposed = false;
	let checking = false;
	const checkOnce = async () => {
		if (disposed || checking) return;
		checking = true;
		try {
			const snapshot = await probeAgentToolingEnvironment();
			if (!disposed) {
				await projectAgentToolingUpdateNotice(snapshot, {
					runCommand: runShell,
				});
			}
		} catch {
			// A transient probe failure leaves the last known notice intact.
		} finally {
			checking = false;
		}
	};
	const initial = window.setTimeout(() => void checkOnce(), 10_000);
	const interval = setMaintenanceLaneInterval(
		() => void checkOnce(),
		60 * 60 * 1000,
		"tooling-update-check",
	);
	return () => {
		disposed = true;
		window.clearTimeout(initial);
		clearMaintenanceLaneInterval(interval);
	};
}
