// Production Work start queue and Settings › Agents › Working agents limit (#4858)
// over canned backend responses for `pnpm ui:capture`.
// `?scene=` picks:
//   `few`, `many`, `narrow`, `detail-limit`, `detail-removed-account`,
//   `composer-limited`, `few-ko`, `settings-auto`, `settings-limit`, `settings-auto-ko`.
import { createRoot } from "react-dom/client";
import { WorkingAgentsLimitSetting } from "@/components/settings/WorkingAgentsLimitSetting";
import { SettingRow, SettingsSection } from "@/components/settings/SettingsSection";
import { Segmented } from "@/components/ui/segmented";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkConversationList } from "@/components/work/WorkConversationList";
import { WorkMain } from "@/components/work/WorkMain";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { ensureLangLoaded, setLang, t } from "@/lib/i18n";
import type {
	ComputerRoom,
	QueuedStartDetail,
	QueuedStartLimitSnapshot,
} from "@/lib/ipc/dureAgentStartQueue";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import { createFakeTeamHost, type FakeOrganization } from "@/lib/team/client/fakeTeamClient";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversationsState } from "@/lib/team/direct/directConversations";
import { NEW_AGENT_DRAFT } from "@/lib/work/newAgentDraft";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { queueItemKey } from "@/lib/work/workStartQueue";
import { useWorkStartQueueStore } from "@/lib/work/workStartQueueStore";
import { useStore } from "@/store";
import { managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene") ?? "few";
const lang = scene.endsWith("-ko") ? "ko" : "en";
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;

const baseScene = scene.replace(/-ko$/, "");
const route = testDureBackendRouteAuthority("local", "qa-gen-1", "local");
const serverRoute = testDureBackendRouteAuthority("ssh-build-box", "qa-ssh-gen-1", "ssh-build-box");
const answer = (result: unknown, forRoute = route) => ({
	schemaVersion: 1,
	backendId: forRoute.backend.id,
	backendGeneration: forRoute.backend.generation,
	routeAuthority: forRoute,
	result,
});

const NOW = Date.now();
const MINUTE = 60_000;
const HOUR = 60 * MINUTE;

// Keep "today" safely on the same calendar day even late at night.
const endOfToday = new Date(NOW);
endOfToday.setHours(23, 45, 0, 0);
const sameDayResetMs =
	NOW + 2 * HOUR < endOfToday.getTime()
		? NOW + 2 * HOUR
		: Math.min(endOfToday.getTime(), NOW + 20 * MINUTE);
const tomorrowResetMs = NOW + 26 * HOUR;

const room: ComputerRoom = {
	workingAgents: 4,
	maxWorking: 4,
	configuredMaxWorking: baseScene === "settings-limit" ? 4 : null,
	autoMaxWorking: 4,
	loadLevel: "normal",
	memoryLevel: "normal",
};

const DETAILS: QueuedStartDetail[] = [
	{
		queueId: "queue-1",
		idempotencyKey: "key-queue-1",
		position: 1,
		title: "Audit API retry error paths",
		projectName: "cedar",
		providerId: "claude",
		accountName: "Work",
		model: "sonnet",
		effort: "high",
		permissionMode: "require_approvals",
		notePreview: "Inspect every error path in the backend client and add tests.",
		note: "Inspect every error path in the backend client, verify stale route authority retries, and add regression tests for edge cases.",
		attachments: ["/work/cedar/docs/retry-trace.log"],
		createdAtMs: NOW - 18 * MINUTE,
		updatedAtMs: NOW - 18 * MINUTE,
		waitReason: {
			kind: "computer_busy",
			workingAgents: 4,
			maxWorking: 4,
			loadCritical: false,
			memoryCritical: false,
		},
		canStartNow: true,
		unreadable: false,
		restore: {
			start: {
				schemaVersion: 1,
				idempotencyKey: "key-queue-1",
				note: "Inspect every error path in the backend client, verify stale route authority retries, and add regression tests for edge cases.",
				attachments: ["/work/cedar/docs/retry-trace.log"],
				place: { kind: "folder", path: "/work/cedar" },
				providerId: "claude",
				model: "sonnet",
				effort: "high",
			},
			permissionInherited: true,
			source: "desktop_or_cli",
			notify: null,
			noRecovery: false,
			ephemeral: false,
		},
	},
	{
		queueId: "queue-2",
		idempotencyKey: "key-queue-2",
		position: 2,
		title: "Write release notes for v0.4",
		projectName: "cedar",
		providerId: "claude",
		accountName: "Personal",
		model: "opus",
		effort: "medium",
		permissionMode: "auto_edit",
		notePreview: "Summarize every merged PR since last Friday.",
		note: "Summarize every merged PR since last Friday and group fixes by desktop, CLI, and phone.",
		createdAtMs: NOW - 12 * MINUTE,
		updatedAtMs: NOW - 12 * MINUTE,
		waitReason: {
			kind: "usage_limit",
			providerId: "claude",
			accountName: "Personal",
			resetsAtMs: sameDayResetMs,
			fromLaunch: false,
		},
		canStartNow: false,
		unreadable: false,
		restore: {
			start: {
				schemaVersion: 1,
				idempotencyKey: "key-queue-2",
				note: "Summarize every merged PR since last Friday and group fixes by desktop, CLI, and phone.",
				place: { kind: "folder", path: "/work/cedar" },
				providerId: "claude",
				model: "opus",
				effort: "medium",
				permissionOverride: "auto_edit",
			},
			permissionInherited: false,
			source: "desktop_or_cli",
			notify: null,
			noRecovery: false,
			ephemeral: false,
		},
	},
	{
		queueId: "queue-3",
		idempotencyKey: "key-queue-3",
		position: 3,
		title: "Migrate billing webhooks",
		projectName: "grove",
		providerId: "codex",
		accountName: "Old Team",
		model: "gpt-5.4",
		effort: "high",
		permissionMode: "require_approvals",
		notePreview: "Verify webhook signature checks and replay protection.",
		note: "Verify webhook signature checks, add replay protection, and update integration fixtures.",
		createdAtMs: NOW - 7 * MINUTE,
		updatedAtMs: NOW - 7 * MINUTE,
		waitReason: {
			kind: "account_removed",
			providerId: "codex",
			accountName: "Old Team",
			fromLaunch: false,
		},
		canStartNow: false,
		unreadable: false,
		restore: {
			start: {
				schemaVersion: 1,
				idempotencyKey: "key-queue-3",
				note: "Verify webhook signature checks, add replay protection, and update integration fixtures.",
				place: { kind: "folder", path: "/work/grove" },
				providerId: "codex",
				executionProfile: {
					kind: "credential_reference",
					reference_id: "removed-team",
					credential_generation: "gen-old",
				},
				accountChoice: "fixed",
				model: "gpt-5.4",
				effort: "high",
			},
			permissionInherited: true,
			source: "desktop_or_cli",
			notify: null,
			noRecovery: false,
			ephemeral: false,
		},
	},
	{
		queueId: "queue-4",
		idempotencyKey: "key-queue-4",
		position: 4,
		title: "Benchmark search indexing",
		projectName: "cedar",
		providerId: "codex",
		accountName: "Work",
		model: "gpt-5.4",
		effort: "medium",
		permissionMode: "require_approvals",
		notePreview: "Measure cold and warm query latency across 50k messages.",
		note: "Measure cold and warm query latency across 50k messages.",
		createdAtMs: NOW - 5 * MINUTE,
		updatedAtMs: NOW - 5 * MINUTE,
		waitReason: {
			kind: "usage_limit",
			providerId: "codex",
			accountName: "Work",
			resetsAtMs: tomorrowResetMs,
			fromLaunch: false,
		},
		canStartNow: false,
		unreadable: false,
	},
	{
		queueId: "queue-5",
		idempotencyKey: "key-queue-5",
		position: 5,
		title: "Check iOS layout spacing",
		projectName: "cedar",
		providerId: "claude",
		accountName: "Work",
		model: "retired-preview",
		effort: null,
		permissionMode: "require_approvals",
		notePreview: "Inspect compact phone spacing on small viewports.",
		note: "Inspect compact phone spacing on small viewports.",
		createdAtMs: NOW - 3 * MINUTE,
		updatedAtMs: NOW - 3 * MINUTE,
		waitReason: {
			kind: "model_unavailable",
			providerId: "claude",
			model: "retired-preview",
			fromLaunch: false,
		},
		canStartNow: false,
		unreadable: false,
	},
	{
		queueId: "queue-6",
		idempotencyKey: "key-queue-6",
		position: 6,
		title: "Run database schema check",
		projectName: "grove",
		providerId: "claude",
		accountName: "Work",
		model: "sonnet",
		effort: null,
		permissionMode: "bypass_approvals",
		notePreview: "Confirm forward-only SQLite migrations are idempotent.",
		note: "Confirm forward-only SQLite migrations are idempotent.",
		createdAtMs: NOW - 1 * MINUTE,
		updatedAtMs: NOW - 1 * MINUTE,
		waitReason: {
			kind: "permission_removed",
			providerId: "claude",
		},
		canStartNow: false,
		unreadable: false,
	},
];

if (baseScene.startsWith("checking")) {
	DETAILS[0] = {
		...DETAILS[0],
		providerId: "auto", accountName: null, model: null, effort: null,
		waitReason: { kind: "start_blocked", code: "agent_spawn_provider_checking", fromLaunch: false },
	};
}
const activeDetails = baseScene === "many" ? DETAILS : DETAILS.slice(0, 3);
const SERVER_DETAIL: QueuedStartDetail = {
	queueId: "queue-server-1",
	idempotencyKey: "key-queue-server-1",
	position: 1,
	title: "Run Linux integration suite",
	projectName: "cedar",
	providerId: "codex",
	accountName: "Work",
	model: "gpt-5.4",
	effort: "high",
	permissionMode: "require_approvals",
	notePreview: "Run the full Linux integration tests and check release artifacts.",
	note: "Run the full Linux integration tests on build-box and report any flaky timings or missing artifacts.",
	createdAtMs: NOW - 6 * MINUTE,
	updatedAtMs: NOW - 6 * MINUTE,
	waitReason: {
		kind: "computer_busy",
		workingAgents: 4,
		maxWorking: 4,
		loadCritical: false,
		memoryCritical: false,
	},
	canStartNow: true,
	unreadable: false,
};
const detailById = new Map(
	[...activeDetails, SERVER_DETAIL].map((item) => [item.queueId, item]),
);

const bridge = (
	window as unknown as {
		__TAURI_INTERNALS__?: {
			invoke(command: string, args?: Record<string, unknown>): Promise<unknown>;
		};
	}
).__TAURI_INTERNALS__;
if (bridge) {
	const original = bridge.invoke.bind(bridge);
	bridge.invoke = async (command, args = {}) => {
		if (command === "dure_backend_route_assert") return route;
		if (command === "local_repository_status") return { status: "repository" };
		if (command === "scan_worktrees") {
			return [{ path: "/work/cedar", branch: "main", isMain: true }];
		}
		if (command === "list_branches") return [{ name: "main" }];
		if (command === "dure_backend_request") {
			const op = args.operation;
			if (op === "agent_spawn.queue.list") {
				return answer({ schemaVersion: 1, items: activeDetails, room });
			}
			if (op === "agent_spawn.queue.get") {
				const body = (args.body ?? {}) as { queueId?: string };
				const item = body.queueId ? detailById.get(body.queueId) : undefined;
				if (item) {
					const forRoute =
						item.queueId === SERVER_DETAIL.queueId ? serverRoute : route;
					return answer({ schemaVersion: 1, item, room }, forRoute);
				}
			}
			if (op === "agent_spawn.queue.limit_get") {
				return answer({ schemaVersion: 1, room });
			}
			if (op === "agent_spawn.suggest_name") {
				return answer({
					schemaVersion: 1,
					name: "Audit API retry error paths",
				});
			}
			if (op === "provider_recovery.get") {
				const body = (args.body ?? {}) as { providerId?: string };
				const providerId = body.providerId ?? "claude";
				return answer({
					schemaVersion: 1,
					providerId,
					policy: null,
					profiles: [
						{
							schemaVersion: 1,
							providerId,
							referenceId: `${providerId}-personal`,
							credentialGeneration: "credential-1",
						},
					],
					logins: [
						{
							credentialGeneration: "credential-1",
							signedIn: true,
							usage: {
								capturedAtMs: NOW,
								fiveHour: {
									usedPercent: baseScene === "composer-limited" ? 100 : 25,
									resetsAtMs: sameDayResetMs,
								},
								weekly: {
									usedPercent: baseScene === "composer-limited" ? 100 : 40,
									resetsAtMs: tomorrowResetMs,
								},
							},
						},
					],
				});
			}
			if (op === "provider_catalog.read") {
				return answer({
					schemaVersion: 1,
					models: [
						{
							value: "sonnet",
							displayName: "Sonnet",
							supportsEffort: true,
							supportedEffortLevels: ["medium", "high"],
						},
						{
							value: "opus",
							displayName: "Opus",
							supportsEffort: true,
							supportedEffortLevels: ["medium", "high"],
						},
					],
				});
			}
		}
		return original(command, args);
	};
}

if (baseScene.startsWith("settings-")) {
	const snapshot: QueuedStartLimitSnapshot = {
		room:
			baseScene === "settings-limit"
				? { ...room, maxWorking: 4, configuredMaxWorking: 4 }
				: { ...room, maxWorking: 4, configuredMaxWorking: null },
		routeAuthority: route,
	};

	createRoot(document.getElementById("root")!).render(
		<TooltipProvider>
			<div className="min-h-screen bg-background p-8 text-foreground">
				<div className="mx-auto max-w-2xl">
					<SettingsSection
						first
						label={t("settings.agents.new")}
						className="gap-3"
					>
						<SettingRow
							title={t("settings.general.defaultAgentPane.title")}
							align="center"
						>
							<Segmented<"terminal" | "chat">
								variant="pills"
								value="chat"
								onChange={() => {}}
								options={[
									{ value: "terminal", label: t("common.terminal") },
									{
										value: "chat",
										label: t("settings.general.defaultAgentPane.chat"),
									},
								]}
							/>
						</SettingRow>
						<WorkingAgentsLimitSetting
							read={async () => snapshot}
							configure={async (maxWorking, prev) => ({
								...prev,
								room: {
									...prev.room,
									maxWorking: maxWorking ?? prev.room.autoMaxWorking,
									configuredMaxWorking: maxWorking,
								},
							})}
						/>
					</SettingsSection>
				</div>
			</div>
		</TooltipProvider>,
	);
} else {
	const ORG = "org-personal";
	const ME = "prn-me";
	const TALKS = [
		{ name: "cargo-tests", minutes: 3, body: "Running the workspace tests now." },
		{ name: "search-speed", minutes: 9, body: "Finished the benchmark pass." },
	];

	const messages = TALKS.map(({ name, minutes, body }) => ({
		id: `m-${name}`,
		conversation: `dm-${name}`,
		seq: 1,
		author: `prn-${name}`,
		body,
		mentions: [],
		clientId: `cid-${name}`,
		createdAtMs: NOW - minutes * MINUTE,
		replies: 0,
		reactions: [],
	}));

	const seeded: FakeOrganization = {
		workspace: { id: ORG, name: "Personal", principal: ME, personal: true },
		granted: ["organization.read"],
		people: [
			{ kind: "person", id: ME, name: "You", handle: "you" },
			...TALKS.map(({ name }) => ({
				kind: "agent" as const,
				id: `prn-${name}`,
				name,
				handle: name,
				owner: ME,
				agentId: `agent-${name}`,
			})),
		],
		conversations: TALKS.map(({ name }, at) => ({
			conversation: {
				id: `dm-${name}`,
				kind: "dm",
				visibility: "private",
				parties: [ME, `prn-${name}`],
				name,
				lastSeq: 1,
			},
			members: [ME, `prn-${name}`],
			messages: [messages[at]],
			lastReadSeq: 1,
			granted: ["conversation.read", "message.post"],
		})),
	};
	const host = createFakeTeamHost([seeded]);
	const state: DirectConversationsState = {
		rows: TALKS.map(({ name }, at) => ({
			key: `local dm-${name}`,
			source: { profile: "local" },
			conversation: `dm-${name}`,
			kind: "dm",
			with: [
				{
					principal: `prn-${name}`,
					kind: "agent",
					agentId: `agent-${name}`,
					name,
				},
			],
			newest: {
				seq: 1,
				atMs: messages[at].createdAtMs,
				author: messages[at].author,
				text: messages[at].body,
				files: 0,
			},
			unread: 0,
			lastReadSeq: 1,
			notSent: false,
		})),
		sources: [{ profile: "local", state: "ready", notSent: [] }],
		unread: 0,
		asking: 0,
		more: false,
	};
	Object.assign(directConversations(), {
		getState: () => state,
		subscribe: () => () => {},
		watch: () => () => {},
		setSources: () => {},
		workspaceOf: () => ({ organization: ORG, person: ME, client: host.client }),
		heardReadMark: () => {},
	});

	const project = {
		id: "cedar",
		name: "cedar",
		path: "/work/cedar",
		kind: "local" as const,
		isRepo: true,
	};
	const agents = TALKS.map(({ name }, at) =>
		managedAgentFixture({
			id: `agent-${name}`,
			name,
			branch: name,
			projectId: project.id,
			worktreePath: `/work/cedar/.worktrees/${name}`,
			provider: at === 0 ? "claude" : "codex",
			sessionId: `session-${name}`,
			runtimeBinding: managedBindingFixture({ sessionId: `session-${name}` }),
		}),
	);

	useStore.setState((prev) => ({
		projects: [project],
		agents,
		sshHosts: [
			{
				id: "ssh-build-box",
				name: "build-box",
				host: "backend.example.test",
				port: 22,
				user: "dure",
				auth: "auto",
			},
		],
		accounts: [
			{
				id: "claude-personal",
				name: "Personal",
				provider: "claude",
				dir: "/qa/accounts/claude-personal",
			},
			{
				id: "codex-work",
				name: "Work",
				provider: "codex",
				dir: "/qa/accounts/codex-work",
			},
		],
		installedAgents: ["claude", "codex"],
		activeAccounts: { claude: "claude-personal", codex: "codex-work" },
		uiPrefs: { ...prev.uiPrefs, defaultProvider: "claude" },
		sessionAgentRuntimeState: Object.fromEntries(
			agents.map(({ sessionId }, at) => [
				sessionId,
				{
					terminalEpoch: "terminal-1",
					revision: "3",
					observedThroughOutputSeq: "9",
					lifecycle: "running",
					activity: at === 0 ? "working" : "waiting",
					attention: "none",
					source: "provider_event",
					turnCompletedCount: "1",
				} as const,
			]),
		),
		sessionAgentRuntimeObservers: Object.fromEntries(
			agents.map(({ sessionId }) => [sessionId, { stream: "terminal-1" }]),
		),
	}));

	useAgentAttention.setState({
		displayStates: {
			"agent-cargo-tests": "working",
			"agent-search-speed": "waiting",
		},
	});

	const selectedQueueId =
		baseScene === "detail-limit"
			? "queue-2"
			: baseScene === "detail-removed-account"
				? "queue-3"
				: baseScene === "many"
					? "queue-3"
					: "queue-1";

	useWorkStartQueueStore.getState().setProfileSnapshot("local", {
		supported: true,
		items: baseScene === "server" ? activeDetails.slice(0, 2) : activeDetails,
		room,
		routeAuthority: route,
	});
	if (baseScene === "server") {
		useWorkStartQueueStore.getState().setProfileSnapshot("ssh-build-box", {
			supported: true,
			items: [SERVER_DETAIL],
			room,
			routeAuthority: serverRoute,
		});
	}

	if (baseScene === "composer-limited") {
		useWorkStartQueueStore.getState().clearSelection();
		useWorkConversationStore.setState({ selected: null, opening: null, all: true });
		useWorkNewStore.setState({
			open: true,
			choices: {
				projectId: project.id,
				hostId: null,
				provider: "claude",
				accountId: "claude-personal",
				model: null,
				effort: null,
				permission: "inherit",
				name: null,
				reportsTo: null,
			},
		});
		useComposerDrafts.getState().change(NEW_AGENT_DRAFT, () => ({
			body: "Audit API retry error paths and add regression tests.",
			files: [],
			sending: false,
		}));
	} else {
		useWorkNewStore.setState({ open: false });
		useWorkConversationStore.setState({ selected: null, opening: null, all: true });
		useWorkStartQueueStore
			.getState()
			.select(
				baseScene === "server"
					? queueItemKey("ssh-build-box", SERVER_DETAIL.queueId)
					: queueItemKey("local", selectedQueueId),
			);
	}

	const narrow = baseScene === "narrow" || baseScene === "checking-narrow";
	createRoot(document.getElementById("root")!).render(
		<TooltipProvider>
			<div className="flex h-screen bg-background text-foreground">
				{baseScene !== "checking-narrow" && <WorkConversationList
					className={
						narrow
							? "w-60 shrink-0 border-r border-glass-hairline bg-sidebar pt-2"
							: "w-64 shrink-0 border-r border-glass-hairline bg-sidebar pt-2"
					}
				/>}
				<main className={narrow ? "relative w-80 shrink-0" : "relative min-w-0 flex-1"}>
					<WorkMain />
				</main>
			</div>
		</TooltipProvider>,
	);
}
