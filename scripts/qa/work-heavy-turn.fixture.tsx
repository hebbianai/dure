// Work waiting line and Settings › Agents limit for `dure turn` (#4860),
// over the canned backend of `pnpm ui:capture`.
// `?scene=` picks: `quiet`, `empty`, `few`, `many`, `narrow`, `few-ko`,
// `settings-auto`, `settings-busy`, `settings-limit`, `settings-auto-ko`.
import { createRoot } from "react-dom/client";
import { HeavyTurnLimitSetting } from "@/components/settings/HeavyTurnLimitSetting";
import { SettingRow, SettingsSection } from "@/components/settings/SettingsSection";
import { Segmented } from "@/components/ui/segmented";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkConversationList } from "@/components/work/WorkConversationList";
import { WorkMain } from "@/components/work/WorkMain";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { ensureLangLoaded, setLang, t } from "@/lib/i18n";
import type { HeavyTurnStatus } from "@/lib/ipc/dureHeavyTurns";
import { createFakeTeamHost, type FakeOrganization } from "@/lib/team/client/fakeTeamClient";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversationsState } from "@/lib/team/direct/directConversations";
import type { HeavyTurnWait } from "@/lib/work/heavyTurnWait";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useStore } from "@/store";
import { managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene") ?? "few";
const lang = scene.endsWith("-ko") ? "ko" : "en";
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;

const baseScene = scene.replace(/-ko$/, "");

const authority = {
	schemaVersion: 1 as const,
	profileId: "local",
	revision: "sha256:0000000000000000000000000000000000000000000000000000000000000001",
	backend: { id: "local", generation: "gen-1" },
	target: { source: "local" as const, hostId: "local" as const },
};

if (baseScene.startsWith("settings-")) {
	const status: HeavyTurnStatus =
		baseScene === "settings-busy"
			? {
					limit: 1,
					defaultLimit: 2,
					configuredLimit: null,
					hostBusy: true,
					loadLevel: "critical",
					routeAuthority: authority,
				}
			: baseScene === "settings-limit"
				? {
						limit: 4,
						defaultLimit: 2,
						configuredLimit: 4,
						hostBusy: false,
						loadLevel: "normal",
						routeAuthority: authority,
					}
				: {
						limit: 2,
						defaultLimit: 2,
						configuredLimit: null,
						hostBusy: false,
						loadLevel: "normal",
						routeAuthority: authority,
					};

	createRoot(document.getElementById("root")!).render(
		<TooltipProvider>
			<div className="min-h-screen bg-background p-8 text-foreground">
				<div className="mx-auto max-w-[680px]">
					<SettingsSection first label={t("settings.agents.new")} className="gap-3">
						<SettingRow title={t("settings.general.defaultAgentPane.title")} align="center">
							<Segmented<"terminal" | "chat">
								variant="pills"
								value="chat"
								onChange={() => {}}
								options={[
									{ value: "terminal", label: t("common.terminal") },
									{ value: "chat", label: t("settings.general.defaultAgentPane.chat") },
								]}
							/>
						</SettingRow>
						<HeavyTurnLimitSetting
							read={async () => status}
							configure={async (limit, prev) => ({
								...prev,
								limit: limit ?? prev.defaultLimit,
								configuredLimit: limit,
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
	const NOW = Date.now();
	const MINUTE = 60_000;
	const NAMES =
		baseScene === "many"
			? ["cargo-tests", "frontend-build", "mobile-vitest", "python-suite", "release-check", "deploy-approval"]
			: [baseScene === "quiet" ? "test-run" : "cargo-tests", "release-notes", "search-speed"];

	const TALKS = NAMES.map((name, at) => ({
		name,
		minutes: baseScene === "quiet" && at === 0 ? 105 : 2 + at * 5,
		body: [
			"Running the workspace tests now.",
			"Updating the release notes for the new turn queue.",
			"Benchmarks finished with zero regressions.",
		][at % 3],
	}));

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
			with: [{ principal: `prn-${name}`, kind: "agent", agentId: `agent-${name}`, name }],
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

	const agents = TALKS.map(({ name }, at) =>
		managedAgentFixture({
			id: `agent-${name}`,
			name,
			branch: name,
			worktreePath: `/repo/.worktrees/${name}`,
			provider: at % 2 === 0 ? "claude" : "codex",
			sessionId: `session-${name}`,
			runtimeBinding: managedBindingFixture({ sessionId: `session-${name}` }),
		}),
	);

	const heavyTurnWaits: Record<string, HeavyTurnWait> =
		baseScene === "empty" || baseScene === "quiet"
			? {}
			: baseScene === "many"
				? {
						"agent-cargo-tests": { program: "cargo", ahead: 1, sinceMs: NOW - 2 * MINUTE },
						"agent-frontend-build": { program: "pnpm", ahead: 2, sinceMs: NOW - 4 * MINUTE },
						"agent-mobile-vitest": { program: "vitest", ahead: 3, sinceMs: NOW - 30_000 },
						"agent-python-suite": { program: "pytest", ahead: 4, sinceMs: NOW - 7 * MINUTE },
						"agent-release-check": { ahead: 5, sinceMs: NOW - 11 * MINUTE },
						"agent-deploy-approval": { program: "cargo", ahead: 1, sinceMs: NOW - 2 * MINUTE },
					}
				: {
						"agent-cargo-tests": { program: "cargo", ahead: 1, sinceMs: NOW - 2 * MINUTE },
					};

	const displayStates = Object.fromEntries(
		agents.map(({ id }, at) => [
			id,
			baseScene === "many" && at === 5
				? ("blocked" as const)
				: at === 0 || (baseScene === "many" && at < 5) || (baseScene === "empty" && at === 0)
					? ("working" as const)
					: ("waiting" as const),
		]),
	);

	useStore.setState({
		projects: [],
		agents,
		sessionAgentRuntimeState: Object.fromEntries(
			agents.map(({ sessionId, id }) => [
				sessionId,
				{
					terminalEpoch: "terminal-1",
					revision: "3",
					observedThroughOutputSeq: "9",
					lifecycle: "running",
					activity: displayStates[id] === "working" ? "working" : "waiting",
					attention: displayStates[id] === "blocked" ? "approval_required" : "none",
					source: "provider_event",
					turnCompletedCount: "1",
					...(baseScene === "quiet" && id === agents[0].id && { quietSinceUnixMs: NOW - 83 * MINUTE }),
				} as const,
			]),
		),
		sessionAgentRuntimeObservers: Object.fromEntries(
			agents.map(({ sessionId }) => [sessionId, { stream: "terminal-1" }]),
		),
	});
	useAgentAttention.setState({ displayStates, heavyTurnWaits });
	useWorkConversationStore.setState({ selected: `local\n${agents[0].id}`, opening: null, all: true });

	const narrow = baseScene === "narrow";
	createRoot(document.getElementById("root")!).render(
		<TooltipProvider>
			<div className="flex h-screen bg-background text-foreground">
				{!narrow && (
					<WorkConversationList className="w-64 shrink-0 border-r border-glass-hairline bg-sidebar pt-2" />
				)}
				<main className={narrow ? "relative w-80" : "relative min-w-0 flex-1"}>
					<WorkMain />
				</main>
			</div>
		</TooltipProvider>,
	);
}
