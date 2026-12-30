import { createRoot } from "react-dom/client";
import { AgentRow } from "@/components/agents/AgentRow";
import {
	ChatTurnFailureActions,
	ChatTurnFailureSurfaceProvider,
} from "@/components/agents/chat/ChatTurnFailureActions";
import { ScheduleAccounts, ScheduleStatus } from "@/components/automations/ScheduleStatus";
import { AccountKeepRow } from "@/components/settings/AccountKeepRow";
import { ProjectAccountsSection } from "@/components/settings/ProjectAccountsSection";
import type { ProjectAccountsPlaceState } from "@/components/settings/useProjectAccountsSettings";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import { agentRowModel } from "@/lib/agents/agentRowModel";
import type { AutomationSchedule } from "@/lib/automations/scheduleContract";
import { ensureLangLoaded, setLang, t } from "@/lib/i18n";
import {
	DEFAULT_ACCOUNT_ID,
	type SelectableProjectAccount,
} from "@/lib/settings/projectAccountsModel";
import { accountMenuLimit } from "@/lib/usage/accountMenuLimit";
import { registeredLoginMeter } from "@/lib/usage/accountUsageMeter";
import { useStore } from "@/store";
import { servedLogin } from "@/test/loginUsageFixture";
import "@/index.css";

const rawScene = new URLSearchParams(location.search).get("scene") ?? "settings-en";
const isKo = rawScene.endsWith("-ko");
const lang = isKo ? "ko" : "en";
const scene = rawScene.replace(/-(en|ko)$/, "");

const noopAsync = async () => {};
const noop = () => {};

function sampleAccounts(): SelectableProjectAccount[] {
	const nowSec = Math.floor(new Date(2026, 10, 24, 10, 0).getTime() / 1000);
	const resetsAt = Math.floor(new Date(2026, 10, 26, 14, 30).getTime() / 1000);
	const fullText =
		accountMenuLimit(
			registeredLoginMeter(
				servedLogin("backup", {
					capturedAt: nowSec,
					weekly: { usedPercent: 100, resetsAt },
				}).usage,
				nowSec,
				null,
			),
			nowSec,
		)?.lines[0]?.warning?.text ?? "";
	return [
		{
			providerId: "claude",
			accountId: DEFAULT_ACCOUNT_ID,
			label: t("common.systemDefault"),
		},
		{
			providerId: "claude",
			accountId: "work",
			label: "Work",
			providerIdentity: "u-work:org-1",
		},
		{
			providerId: "claude",
			accountId: "personal",
			label: "Personal",
			providerIdentity: "u-pers:org-2",
			status: { kind: "signed_out", text: t("agents.status.signedOut") },
		},
		{
			providerId: "claude",
			accountId: "backup",
			label: "Backup",
			providerIdentity: "u-bak:org-1",
			status: { kind: "full", text: fullText },
		},
		{
			providerId: "codex",
			accountId: DEFAULT_ACCOUNT_ID,
			label: t("common.systemDefault"),
		},
		{
			providerId: "codex",
			accountId: "team-codex",
			label: "Team Codex",
		},
	];
}

function samplePlaces(): ProjectAccountsPlaceState[] {
	const availableAccounts = sampleAccounts();
	return [
		{
			profileId: "local",
			projects: [
				{
					projectId: "open-docs",
					projectName: "Open Docs",
					restricted: false,
					accounts: [],
					outsideAgents: [],
				},
				{
					projectId: "client-app",
					projectName: "Client App",
					restricted: true,
					accounts: [
						{ providerId: "claude", accountId: "work" },
						{ providerId: "claude", accountId: "personal" },
						{ providerId: "claude", accountId: "old-work" },
						{ providerId: "codex", accountId: "team-codex" },
					],
					outsideAgents: [
						{
							agentId: "a1",
							displayName: "Reviewer",
							providerId: "claude",
							accountId: "personal",
						},
					],
				},
				{
					projectId: "billing",
					projectName: "Billing Service",
					restricted: true,
					accounts: [{ providerId: "claude", accountId: "work" }],
					outsideAgents: [
						{ agentId: "b1", displayName: "Planner", providerId: "claude", accountId: "personal" },
						{ agentId: "b2", displayName: "Tester", providerId: "claude", accountId: "personal" },
						{ agentId: "b3", displayName: "Release", providerId: "codex", accountId: DEFAULT_ACCOUNT_ID },
						{ agentId: "b4", displayName: "Docs", providerId: "claude", accountId: "personal" },
						{ agentId: "b5", displayName: "Audit", providerId: "claude", accountId: "personal" },
					],
				},
				{
					projectId: "locked-repo",
					projectName: "Locked Repo",
					restricted: true,
					accounts: [],
					outsideAgents: [],
				},
				{
					projectId: "legacy-config",
					projectName: "Legacy Config",
					restricted: true,
					accounts: [],
					outsideAgents: [],
					unreadable: true,
				},
			],
			availableAccounts,
			loading: false,
		},
		{
			profileId: "build-box",
			server: { profileId: "build-box", name: "Build Box" },
			projects: [
				{
					projectId: "server-api",
					projectName: "Server API",
					restricted: true,
					accounts: [{ providerId: "claude", accountId: "work" }],
					outsideAgents: [],
				},
			],
			availableAccounts,
			loading: false,
		},
	];
}

function SceneView() {
	if (scene === "keep-move") {
		return <InlineConfirmRow wholeQuestion confirmVariant="default"
			question={t("settings.accountKeep.move",{account:"Work",projects:"notes, cedar",agent:"Planner"})}
			confirmLabel={t("work.new.switchAccount",{account:"Work"})}
			onCancel={noop} onConfirm={noop}/>;
	}
	if (scene.startsWith("keep-")) {
		const account=sampleAccounts()[1];
		const place:ProjectAccountsPlaceState={
			...samplePlaces()[0],
			projects:["notes","cedar","Client App"].map(name=>({
				projectId:name,projectName:name,restricted:name==="Client App",
				accounts:name==="Client App"?[account]:[],outsideAgents:[]
			})),
			keeps:{
				records:[{account,projectIds:["notes","cedar"]}],unreadable:[],
				schedules:[{...account,projectId:"Client App",name:"Nightly review"}],
				agents:[{...account,projectId:"Client App",name:"Planner"}],
			}
		};
		return <section className="rounded-md border border-border p-3">
			<AccountKeepRow showName canEdit account={account} place={place} onKeep={noopAsync}
			initial={scene==="keep-warning"?"warning":scene==="keep-picker"?"picker":undefined}/>
		</section>;
	}
	if (scene === "settings") {
		return (
			<ProjectAccountsSection
				places={samplePlaces()}
				mainWindow
				onSave={noopAsync}
				onClear={noopAsync}
			/>
		);
	}
	if (scene === "editor") {
		const places = samplePlaces();
		return (
			<ProjectAccountsSection
				places={[
					{
						...places[0],
						projects: [places[0].projects[3]],
					},
				]}
				mainWindow
				initialEditingProjectId="locked-repo"
				initialEmptyConfirmProjectId="locked-repo"
				onSave={noopAsync}
				onClear={noopAsync}
			/>
		);
	}
	if (scene === "other-app") {
		const places = samplePlaces();
		return (
			<ProjectAccountsSection
				places={[places[1]]}
				mainWindow
				initialEditingProjectId="server-api"
				initialOtherAppProjectId="server-api"
				onSave={noopAsync}
				onClear={noopAsync}
			/>
		);
	}
	if (scene === "read-only") {
		return (
			<ProjectAccountsSection
				places={samplePlaces()}
				mainWindow={false}
				onSave={noopAsync}
				onClear={noopAsync}
			/>
		);
	}
	if (scene === "confirm") {
		return (
			<div className="space-y-4">
				<InlineConfirmRow
					wholeQuestion
					confirmVariant="default"
					question={t("agents.projectAccounts.switchConfirm", {
						account: "Personal",
						project: "Client App",
						agent: "Planner",
					})}
					confirmLabel={t("work.new.switchAccount", {
						account: "Personal",
					})}
					onCancel={noop}
					onConfirm={noop}
				/>
				<InlineConfirmRow
					wholeQuestion
					confirmVariant="default"
					question={t("agents.projectAccounts.switchConfirm", {
						account: "Personal",
						project: "Client App",
						agent: "Planner",
					})}
					confirmLabel={t("agents.projectAccounts.goOnWithButton", {
						provider: "Codex",
						account: "Personal",
					})}
					onCancel={noop}
					onConfirm={noop}
				/>
				<InlineConfirmRow
					wholeQuestion
					confirmVariant="default"
					question={t("agents.projectAccounts.moveNotAllowed", {
						account: "Personal",
						target: "Client App",
						agent: "Planner",
					})}
					confirmLabel={t("agents.projectAccounts.moveButton", {
						target: "Client App",
					})}
					onCancel={noop}
					onConfirm={noop}
				/>
				<InlineConfirmRow
					wholeQuestion
					confirmVariant="default"
					question={t("agents.projectAccounts.moveWidens", {
						target: "Open Docs",
						current: "Client App",
						agent: "Planner",
					})}
					confirmLabel={t("agents.projectAccounts.moveButton", {
						target: "Open Docs",
					})}
					onCancel={noop}
					onConfirm={noop}
				/>
				<p className="text-xs text-muted-foreground">
					{t("agents.projectAccounts.mainWindowOnly")}
				</p>
			</div>
		);
	}
	const continuesAtMs = new Date(2026, 10, 26, 14, 30).getTime();
	const pausedSchedule: AutomationSchedule = {
		schemaVersion: 1,
		scheduleId: "nightly-sync",
		revision: 1,
		name: "Nightly Sync",
		enabled: false,
		expression: "0 2 * * *",
		timezone: "UTC",
		createdAtMs: Date.now() - 86_400_000,
		updatedAtMs: Date.now() - 300_000,
		autoPause: { reason: "project_accounts", atMs: Date.now() - 300_000 },
		runTemplate: {
			projectId: "client-app",
			providerId: "claude",
			prompt: "Check status",
			executionProfile: {
				kind: "credential_reference",
				reference_id: "personal",
				credential_generation: "gen-1",
			},
		},
	};
	return (
		<div className="space-y-6">
			<section className="space-y-2 rounded-lg border border-border p-3 text-xs">
				<ChatTurnFailureSurfaceProvider
					recovery={{
						continuesAtMs,
						held: {
							reason: "project_accounts",
							account: "Work",
							project: "Client App",
							projectId: "client-app",
							profileId: "local",
						},
					}}
				>
					<ChatTurnFailureActions failure={{ recoveries: ["switch_account"] }} />
				</ChatTurnFailureSurfaceProvider>
			</section>
			<section className="space-y-2 rounded-lg border border-border p-3 text-xs">
				<ChatTurnFailureSurfaceProvider
					recovery={{
						held: {
							reason: "project_accounts",
							account: "Work",
							project: "Client App",
							projectId: "client-app",
							profileId: "local",
						},
					}}
				>
					<ChatTurnFailureActions failure={{ recoveries: ["switch_account"] }} />
				</ChatTurnFailureSurfaceProvider>
			</section>
			<section className="rounded-lg border border-border p-2">
				<AgentRow
					row={agentRowModel({
						agentId: "agent-held",
						title: "Planner",
						projectName: "Client App",
						state: "error",
						continuesAtMs,
						heldReason: "project_accounts",
					})}
				/>
			</section>
			<section className="space-y-2 rounded-lg border border-border p-3 text-xs">
				<div className="flex flex-wrap items-center gap-1.5 text-muted-foreground">
					<ScheduleStatus schedule={pausedSchedule} profileId="local" />
					<ScheduleAccounts
						reason="project_accounts"
						profileId="local"
						projectId="client-app"
					/>
				</div>
				<div className="text-muted-foreground">
					<ScheduleStatus schedule={pausedSchedule} profileId="local" row />
				</div>
			</section>
		</div>
	);
}

async function render() {
	await ensureLangLoaded(lang);
	setLang(lang);
	document.documentElement.lang = lang;
	useStore.setState({
		projects: [
			{
				id: "client-app",
				name: "Client App",
				path: "/repo/client-app",
				kind: "local",
				isRepo: true,
			},
		],
		accounts: [
			{
				id: "personal",
				provider: "claude",
				name: "Personal",
				dir: "/accounts/personal",
			},
		],
	});
	createRoot(document.getElementById("root")!).render(
		<main className="p-4 text-foreground">
			<SceneView />
		</main>,
	);
}

void render();
