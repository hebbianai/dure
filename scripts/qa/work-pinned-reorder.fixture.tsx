// The Work sidebar Pinned group during drag reorder, drag-to-pin, and row-menu
// Move up / Move down (#5685). `?scene=drag-reorder|drag-pin|menu`.
import { useEffect } from "react";
import { createRoot } from "react-dom/client";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkConversationList } from "@/components/work/WorkConversationList";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversationsState } from "@/lib/team/direct/directConversations";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import "@/index.css";

const scene =
	new URLSearchParams(location.search).get("scene") ?? "drag-reorder";
await ensureLangLoaded("en");
setLang("en");
document.documentElement.lang = "en";

const NOW = Date.now();
const PROJECT = {
	id: "proj-core",
	name: "dure",
	path: "/workspace/dure",
	isRepo: true,
	kind: "local" as const,
};

const AGENTS = [
	{
		id: "agent-release",
		name: "release-notes",
		provider: "claude" as const,
		state: "working" as const,
		pinned: true,
		minutes: 2,
		text: "Drafting the changelog for this week's release.",
	},
	{
		id: "agent-search",
		name: "search-index",
		provider: "codex" as const,
		state: "waiting" as const,
		pinned: true,
		minutes: 9,
		text: "Indexed all workspace documents in 1.4s.",
	},
	{
		id: "agent-sync",
		name: "window-sync",
		provider: "gemini" as const,
		state: "waiting" as const,
		pinned: true,
		minutes: 18,
		text: "Verified multi-window convergence tests.",
	},
	{
		id: "agent-tests",
		name: "ci-checks",
		provider: "claude" as const,
		state: "waiting" as const,
		pinned: true,
		minutes: 34,
		text: "All frontend suites passed.",
	},
	{
		id: "agent-docs",
		name: "docs-links",
		provider: "codex" as const,
		state: "waiting" as const,
		pinned: false,
		minutes: 41,
		text: "Checked local links in README and contributing guide.",
	},
	{
		id: "agent-perf",
		name: "sidebar-perf",
		provider: "claude" as const,
		state: "waiting" as const,
		pinned: false,
		minutes: 55,
		text: "Measured scroll frame timings on 40 rows.",
	},
] as const;

const directState: DirectConversationsState = {
	rows: AGENTS.map((entry) => ({
		key: `local dm-${entry.id}`,
		source: { profile: "local" },
		conversation: `dm-${entry.id}`,
		kind: "dm",
		with: [
			{
				principal: `prn-${entry.id}`,
				kind: "agent",
				agentId: entry.id,
				name: entry.name,
			},
		],
		newest: {
			seq: 1,
			atMs: NOW - entry.minutes * 60_000,
			author: `prn-${entry.id}`,
			text: entry.text,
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
	getState: () => directState,
	subscribe: () => () => {},
	watch: () => () => {},
	setSources: () => {},
	heardReadMark: () => {},
});

useStore.setState({
	projects: [PROJECT],
	agents: AGENTS.map((entry) =>
		agentFixture({
			id: entry.id,
			name: entry.name,
			displayName: entry.name,
			nameSupplied: true,
			provider: entry.provider,
			projectId: PROJECT.id,
			sessionId: `session-${entry.id}`,
		}),
	),
	pinnedPanes: Object.fromEntries(
		AGENTS.filter((entry) => entry.pinned).map((entry) => [
			`@agent:local\n${entry.id}`,
			true,
		]),
	),
});
useAgentAttention.setState({
	displayStates: Object.fromEntries(
		AGENTS.map((entry) => [entry.id, entry.state]),
	),
});
useWorkConversationStore.setState({
	opening: null,
	all: true,
	selected: "local\nagent-release",
});

function SceneDriver() {
	useEffect(() => {
		let frame1 = 0;
		let frame2 = 0;
		frame1 = requestAnimationFrame(() => {
			frame2 = requestAnimationFrame(() => {
				const pinnedGroup = document.querySelector<HTMLElement>(
					'[data-slot="work-group"][data-group-kind="pinned"]',
				);
				const rowItem = (id: string) =>
					[...document.querySelectorAll<HTMLElement>("li[data-work-row-key]")].find(
						(element) => element.dataset.workRowKey === `local\n${id}`,
					);
				const rowButton = (id: string) =>
					rowItem(id)?.querySelector<HTMLButtonElement>("button") ?? null;

				if (scene === "menu") {
					const button = rowButton("agent-search");
					if (!button) return;
					const rect = button.getBoundingClientRect();
					button.dispatchEvent(
						new MouseEvent("contextmenu", {
							bubbles: true,
							cancelable: true,
							clientX: rect.left + 120,
							clientY: rect.top + rect.height / 2,
						}),
					);
					return;
				}

				if (!pinnedGroup) return;
				const sourceId =
					scene === "drag-pin" ? "agent-docs" : "agent-sync";
				const targetId =
					scene === "drag-pin" ? "agent-search" : "agent-release";
				const sourceButton = rowButton(sourceId);
				const targetItem = rowItem(targetId);
				if (!sourceButton || !targetItem) return;

				const transfer = new DataTransfer();
				const sourceRect = sourceButton.getBoundingClientRect();
				sourceButton.dispatchEvent(
					new DragEvent("dragstart", {
						bubbles: true,
						cancelable: true,
						dataTransfer: transfer,
						clientX: sourceRect.left + 40,
						clientY: sourceRect.top + sourceRect.height / 2,
					}),
				);

				const targetRect = targetItem.getBoundingClientRect();
				const hoverY = targetRect.top + 6;
				const hoverX = targetRect.left + 60;
				pinnedGroup.dispatchEvent(
					new DragEvent("dragenter", {
						bubbles: true,
						cancelable: true,
						dataTransfer: transfer,
						clientX: hoverX,
						clientY: hoverY,
					}),
				);
				pinnedGroup.dispatchEvent(
					new DragEvent("dragover", {
						bubbles: true,
						cancelable: true,
						dataTransfer: transfer,
						clientX: hoverX,
						clientY: hoverY,
					}),
				);
			});
		});
		return () => {
			cancelAnimationFrame(frame1);
			cancelAnimationFrame(frame2);
		};
	}, []);
	return null;
}

createRoot(document.getElementById("root")!).render(
	<TooltipProvider>
		<div className="flex h-screen bg-background text-foreground">
			<div
				className="flex h-full shrink-0 border-r border-border bg-sidebar"
				style={{ width: 304 }}
			>
				<WorkConversationList className="w-full pt-2" />
			</div>
			<SceneDriver />
		</div>
	</TooltipProvider>,
);
