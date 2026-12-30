/** Isolated fixtures of the real New and conversation views, with invented data. */
import "../src/styles.css";
import { createNewAgentView } from "../src/newAgentView";
import { t } from "../src/i18n";
import { keepNew, type NewOffer } from "../src/newAgent";
import {
	DEFAULT_SETTINGS_PREFERENCES,
	saveSettingsPreferences,
} from "../src/settingsPreferences";
import { createTalkView } from "../src/talkView";
import { renderAgentChatScreen } from "../src/agentChatView";
import type { Launch } from "../src/homeListing";
import { newFailed, newOffer, newResult, answered } from "./newAgentFixture";

const query = new URLSearchParams(location.search);
const scene = query.get("scene") ?? "empty";
const korean = query.get("lang") === "ko";
localStorage.clear();
saveSettingsPreferences({
	...DEFAULT_SETTINGS_PREFERENCES,
	language: korean ? "ko" : "en",
});
document.documentElement.lang = korean ? "ko" : "en";
const root = document.querySelector<HTMLElement>("#app");
if (!root) throw new Error("Fixture root missing");
const host = root;
const note = korean
	? "로그인 화면을 개선하고 작은 화면에서도 읽기 쉽게 해 주세요."
	: "Improve the sign-in page and make it easy to read on small screens.";
const chosenProfile = {
	kind: "credential_reference" as const,
	reference_id: "demo-work",
};
const dayMs = 24 * 60 * 60 * 1000;
const nowMs = Date.now();
const captureOffer =
	scene === "accounts-expiring"
		? {
				...newOffer,
				accounts: [
					{
						label: "work",
						executionProfile: {
							kind: "credential_reference" as const,
							reference_id: "demo-work",
						},
						availability: "limit_reached",
						usage: "100%",
						loginExpiresAtMs: nowMs + dayMs,
					},
					{
						label: "research",
						executionProfile: {
							kind: "credential_reference" as const,
							reference_id: "demo-research",
						},
						availability: "unknown",
						usage: "40%",
						loginExpiresAtMs: nowMs + 5 * dayMs,
					},
					{
						label: "fresh",
						executionProfile: {
							kind: "credential_reference" as const,
							reference_id: "demo-fresh",
						},
						availability: "unknown",
						usage: "12%",
						loginExpiresAtMs: nowMs + 14 * dayMs,
					},
					{
						label: "spare",
						executionProfile: {
							kind: "credential_reference" as const,
							reference_id: "demo-spare",
						},
						availability: "signed_out",
					},
				],
				defaults: { permissionOverride: "require_approvals" as const },
			}
		: {
				...newOffer,
				defaults: { permissionOverride: "require_approvals" as const },
			};
// A fresh New, with nothing chosen yet, on a computer that names every
// default (fresh), names no provider (no-default) or offers none (no-provider).
// The project's tasks use Codex Cloud when possible (#4429).
const inCloud = scene.startsWith("cloud");
const longName = query.has("long") ? "design-review-workstation-second-floor" : "Studio";
const cloudCode = ({ "cloud-refused": "cloud_usage_limit", "cloud-start-refused": "cloud_start_refused" } as Record<string, string | undefined>)[scene];
const cloudFailed = newFailed("structured_prompt_delivery", cloudCode ?? "cloud_turn_failed",
	// Codex's own line, longer than New quotes it.
	scene === "cloud-start-refused" ? `thread/start failed: upstream rejected the request. Request ID: ${"a8312d07bf59".repeat(16)}` : undefined);
const cloudResult = {
	...cloudFailed,
	receipt: {
		...cloudFailed.receipt!,
		plan: {
			agentId: "agent-demo",
			request: { agentName: "improve-the-sign-in", providerId: "codex", worktree: { kind: "cloud" } },
		},
	},
	placeNotice: { kind: "cloud", account: "Work" },
	...(cloudCode ? { cloudRefused: cloudCode } : {}),
};
const launches: Record<string, Launch> = {
	"cloud-sent": {
		seq: 1,
		place: { notice: { kind: "cloud", account: "Work", leftPercent: 62, setFor: "owner/name" }, providerId: "codex", computer: longName },
	},
	"cloud-here": {
		seq: 1,
		place: { notice: { kind: "here", why: { reason: "unpublished", files: 3 } }, providerId: "codex", computer: longName },
	},
};
const freshOffers: Record<string, typeof newOffer> = {
	fresh: newOffer,
	...(inCloud ? { [scene]: { ...newOffer, cloudProjects: ["demo-project"], defaults: { providerId: "codex" } } } : {}),
	"no-default": { ...newOffer, defaults: {} },
	"no-provider": { ...newOffer, providers: [], defaults: {} },
};
const fresh = freshOffers[scene];
const permissionProvider = scene === "permissions-goose" ? "goose"
	: scene === "permissions-oh-my-pi" ? "oh-my-pi"
	: scene === "permissions-claude" ? "claude" : undefined;
const longProject = "enterprise-billing-and-customer-portal-v2";
// The accounts other projects keep (#3734).
const keptElsewhere = [
	{ accountId: "demo-work", keptFor: ["notes"] },
	{ accountId: "demo-backup", keptFor: ["notes", "design-system"] },
	{ accountId: "demo-personal", keptFor: ["household"] },
];
const isProjectAccountsScene = scene.startsWith("project-accounts-");
const projectAccountsOffer: NewOffer = {
	...newOffer,
	projects: [{ projectId: "demo-project", name: longProject, pathHint: `/work/${longProject}` }],
	accounts: [
		{ label: "Provider default", executionProfile: { kind: "provider_default" } },
		{
			label: "work",
			executionProfile: { kind: "credential_reference", reference_id: "demo-work" },
			availability: "unknown",
			usage: "34%",
		},
		{
			label: "backup",
			executionProfile: { kind: "credential_reference", reference_id: "demo-backup" },
			availability: "unknown",
			usage: "12%",
		},
		{
			label: "personal",
			executionProfile: { kind: "credential_reference", reference_id: "demo-personal" },
			availability: "unknown",
			usage: "8%",
		},
	],
	projectAccounts: {
		"demo-project":
			scene === "project-accounts-empty"
				? { allowed: [] }
				: scene === "project-accounts-unreadable"
					? { unreadable: true }
				: scene === "project-accounts-kept"
					? { allowed: ["demo-work"], restricted: false, keptAccounts: keptElsewhere.slice(1) }
				: scene === "project-accounts-kept-empty"
					? { allowed: [], restricted: false, keptAccounts: [{ accountId: "default", keptFor: ["household"] }, ...keptElsewhere] }
					: { allowed: ["demo-work", "demo-backup"] },
	},
	defaults: { providerId: "claude", permissionOverride: "require_approvals" },
};
const sceneOffer: NewOffer = isProjectAccountsScene
	? projectAccountsOffer
	: permissionProvider ? {
	...newOffer,
	providers: [...newOffer.providers, { providerId: "goose", label: "Goose" }, { providerId: "oh-my-pi", label: "Oh My Pi" }],
	defaults: { providerId: permissionProvider, permissionOverride: "require_approvals" },
	permissions: permissionProvider === "goose" ? ["require_approvals"] : newOffer.permissions,
	commandApproval: permissionProvider === "goose" ? "does_not_ask" : "asks",
	commandApprovalInTerminal: permissionProvider === "oh-my-pi" || undefined,
} : fresh ?? captureOffer;
if (inCloud) keepNew(localStorage, {
	version: 1,
	draft: {
		hubId: "demo-server",
		placeLabel: "Website",
		note,
		place: { kind: "project", projectId: "demo-project" },
		...(scene === "cloud-picked" ? { model: "opus" } : {}),
	},
});
else if (isProjectAccountsScene) keepNew(localStorage, {
	version: 1,
	draft: {
		hubId: "demo-computer",
		placeLabel: longProject,
		note,
		place: { kind: "project", projectId: "demo-project" },
		providerId: "claude",
	},
});
else if (!fresh) keepNew(localStorage, {
	version: 1,
	draft: {
		hubId: "demo-computer",
		placeLabel: "Website",
		note: ["lead", "after", "offline", "failed", "failed-branch", "removed"].includes(scene) ? note : "",
		place: { kind: "project", projectId: "demo-project" },
		providerId: permissionProvider ?? "claude",
		...(permissionProvider ? {} : { executionProfile: chosenProfile, model: "opus", effort: "high" }),
	},
	...(["offline", "older"].includes(scene)
		? {
				offer: {
					hubId: "demo-computer",
					selection: JSON.stringify(["claude", chosenProfile]),
					value: captureOffer,
				},
			}
		: {}),
});
let opened = false;
function conversation(): void {
	opened = true;
	const now = Date.now();
	const row = {
		conversation: "conversation-demo",
		kind: "dm" as const,
		with: [
			{
				principal: "principal-demo-agent",
				kind: "agent" as const,
				agentId: "agent-demo",
				name: "improve-the-sign-in",
			},
		],
		newest: {
			seq: 1,
			atMs: now,
			author: "principal-demo-person",
			text: note,
			files: 0,
		},
		unread: 0,
		lastReadSeq: 1,
	};
	const talk = createTalkView({
		row,
		launch: launches[scene],
		computer: "Workbench",
		query: async () => ({
			result: {
				answer: {
					answer: "messages",
					with: {
						messages: [
							{
								id: "message-demo",
								conversation: row.conversation,
								seq: 1,
								author: "principal-demo-person",
								body: note,
								createdAtMs: now,
							},
						],
						more: false,
					},
				},
			},
		}),
		command: async () => ({ result: { reply: { reply: "done" } } }),
		keep: () => {},
		draft: { read: () => undefined, write: () => {} },
		copyText: async () => true,
		showFile: async () => {},
	});
	host.replaceChildren(
		renderAgentChatScreen(
			{ title: row.with[0].name, machine: "Website · Workbench" },
			{ back: () => location.reload(), chat: talk.mount },
		),
	);
	talk.setVisible(true);
}
const view = createNewAgentView({
	storage: localStorage,
	computers: () => [
		{
			id: "demo-computer",
			label: "Workbench",
			reachable: scene !== "offline",
			offered: scene !== "older",
		},
		{ id: "demo-server", label: longName, reachable: true, offered: true },
	],
	refresh: async () => {},
	offer: async () => answered(sceneOffer),
	start: async () =>
		answered(
			["cloud-refused", "cloud-start-refused", "cloud-unknown"].includes(scene)
				? cloudResult
				: scene === "failed"
				? newFailed("structured_launch", "claude_conversation_host_attach_failed", "host_exited_before_ready: capability_boundary_mismatch")
				: ["failed-branch", "removed"].includes(scene)
					? newFailed("worktree", "workspace_branch_already_checked_out")
					: newResult,
		),
	status: async () =>
		answered(
			["cloud-refused", "cloud-start-refused", "cloud-unknown"].includes(scene)
				? cloudResult
				: scene === "removed"
				? {
						...newResult,
						receipt: {
							...newResult.receipt!,
							state: "failed",
							terminalCode: "agent_spawn_discarded",
						},
					}
				: newResult,
		),
	browse: async () => ({
		ok: true,
		path: "/Users/demo/Projects",
		entries: [{ name: "Website", path: "/Users/demo/Projects/Website" }],
		code: null,
		detail: null,
	}),
	createFolder: async (_hub, parent, name) => ({
		ok: true,
		path: `${parent}/${name}`,
		entries: [],
		code: null,
		detail: null,
	}),
	opened: async () => conversation(),
	showQuestion: () => {},
	moveToLead: async () => {},
	close: () => {},
	changed: () => {
		if (!opened) host.replaceChildren(view.render());
	},
});
host.replaceChildren(view.render());
view.open();
// The fixture takes the same visible actions as a person. Screenshots exercise
// the production view; no duplicated screen markup is used here.
setTimeout(() => {
	if (permissionProvider || scene === "run" || scene === "accounts-expiring" || ["project-accounts-list", "project-accounts-kept"].includes(scene))
		host.querySelector<HTMLButtonElement>(".new-agent__run")?.click();
	if (permissionProvider)
		[...host.querySelectorAll<HTMLButtonElement>(".new-agent__choice")]
			.find((row) => row.firstElementChild?.textContent === t("new.permissions"))?.click();
	if (scene === "accounts-expiring" || ["project-accounts-list", "project-accounts-kept"].includes(scene))
		setTimeout(() => {
			const rows = [
				...host.querySelectorAll<HTMLButtonElement>(".new-agent__choice"),
			];
			rows[1]?.click();
		}, 150);
	if (scene === "place")
		host.querySelector<HTMLButtonElement>(".new-agent__to")?.click();
	if (["cloud-run", "cloud-list", "cloud-picked"].includes(scene))
		host.querySelector<HTMLButtonElement>(".new-agent__run")?.click();
	if (["cloud-list", "cloud-picked"].includes(scene))
		setTimeout(() => host.querySelector<HTMLButtonElement>(".new-agent-sheet .new-agent__choice")?.click(), 150);
	if (["after", "failed", "failed-branch", "removed", "cloud-sent", "cloud-here", "cloud-refused", "cloud-start-refused", "cloud-unknown"].includes(scene))
		host.querySelector<HTMLButtonElement>(".chat__send")?.click();
	// Its agent was removed on the computer before the phone asked again.
	if (scene === "removed")
		setTimeout(() => host.querySelector<HTMLButtonElement>(".new-agent__feedback .new-agent__choice")?.click(), 300);
	if (scene === "failed")
		setTimeout(() => host.querySelector<HTMLElement>(".new-agent__details summary")?.click(), 300);
}, 100);
