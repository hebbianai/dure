// Settings → Storage: Agent conversations (#4898) over a canned backend.
// `?scene=`: `empty`, `few`, `many` (default), `stopped`, `confirm`, `removed`,
// and `-ko` variants.
import { useEffect } from "react";
import { createRoot } from "react-dom/client";
import { ConversationStorageSection } from "@/components/settings/ConversationStorageSection";
import { TooltipProvider } from "@/components/ui/tooltip";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import "@/index.css";

const asked = new URLSearchParams(location.search).get("scene") ?? "many";
const scene = asked.replace(/-ko$/, "");
const lang = asked.endsWith("-ko") ? "ko" : "en";
const authority = testDureBackendRouteAuthority("local", "one");

const GIB = 1024 ** 3;
const MIB = 1024 ** 2;
const NOW = Date.now();

function reportFor(name: string) {
	if (name === "empty") {
		return {
			schemaVersion: 1,
			oldCutoffDays: 14,
			retention: {
				claude: {
					present: true,
					cleanupPeriodDays: 30,
					isDefault: true,
					settingsPath: "/Users/dev/.claude/settings.json",
				},
				gemini: {
					present: false,
					enabled: true,
					maxAge: "30d",
					settingsPath: null,
				},
			},
			snapshot: {
				schemaVersion: 1,
				measuredAtMs: NOW - 3 * 60_000,
				stoppedEarly: false,
				elapsedMs: 180,
				totalBytes: 0,
				fileCount: 0,
				oldBytes: 0,
				oldConversationCount: 0,
				helperBytes: 0,
				projects: [],
				other: null,
				providersWithoutCleanup: [],
			},
		};
	}
	if (name === "few") {
		return {
			schemaVersion: 1,
			oldCutoffDays: 14,
			retention: {
				claude: {
					present: true,
					cleanupPeriodDays: 30,
					isDefault: true,
					settingsPath: "/Users/dev/.claude/settings.json",
				},
				gemini: {
					present: false,
					enabled: true,
					maxAge: "30d",
					settingsPath: null,
				},
			},
			snapshot: {
				schemaVersion: 1,
				measuredAtMs: NOW - 15 * 60_000,
				stoppedEarly: false,
				elapsedMs: 420,
				totalBytes: 640 * MIB,
				fileCount: 28,
				oldBytes: 180 * MIB,
				oldConversationCount: 6,
				helperBytes: 95 * MIB,
				projects: [
					{
						projectId: "app",
						displayName: "app",
						totalBytes: 640 * MIB,
						fileCount: 28,
						oldBytes: 180 * MIB,
						oldConversationCount: 6,
						helperBytes: 95 * MIB,
						providers: [
							{
								provider: "claude",
								totalBytes: 640 * MIB,
								fileCount: 28,
								oldBytes: 180 * MIB,
								oldConversationCount: 6,
								helperBytes: 95 * MIB,
							},
						],
					},
				],
				other: null,
				providersWithoutCleanup: [],
			},
		};
	}
	if (name === "stopped") {
		return {
			schemaVersion: 1,
			oldCutoffDays: 14,
			retention: {
				claude: {
					present: true,
					cleanupPeriodDays: 14,
					isDefault: false,
					settingsPath: "/Users/dev/.claude/settings.json",
				},
				gemini: {
					present: true,
					enabled: true,
					maxAge: "7d",
					settingsPath: "/Users/dev/.gemini/settings.json",
				},
			},
			snapshot: {
				schemaVersion: 1,
				measuredAtMs: NOW - 40_000,
				stoppedEarly: true,
				elapsedMs: 30_000,
				totalBytes: 24 * GIB,
				fileCount: 14_200,
				oldBytes: 16 * GIB,
				oldConversationCount: 410,
				helperBytes: 9 * GIB,
				projects: [
					{
						projectId: "dure",
						displayName: "dure",
						totalBytes: 24 * GIB,
						fileCount: 14_200,
						oldBytes: 16 * GIB,
						oldConversationCount: 410,
						helperBytes: 9 * GIB,
						providers: [
							{
								provider: "claude",
								totalBytes: 24 * GIB,
								fileCount: 14_200,
								oldBytes: 16 * GIB,
								oldConversationCount: 410,
								helperBytes: 9 * GIB,
							},
						],
					},
				],
				other: null,
				providersWithoutCleanup: [],
			},
		};
	}
	return {
		schemaVersion: 1,
		oldCutoffDays: 14,
		retention: {
			claude: {
				present: true,
				cleanupPeriodDays: 30,
				isDefault: true,
				settingsPath: "/Users/dev/.claude/settings.json",
			},
			gemini: {
				present: false,
				enabled: true,
				maxAge: "30d",
				settingsPath: null,
			},
		},
		snapshot: {
			schemaVersion: 1,
			measuredAtMs: NOW - 2 * 60 * 60_000,
			stoppedEarly: false,
			elapsedMs: 3_400,
			totalBytes: 72 * GIB,
			fileCount: 49_000,
			oldBytes: 50 * GIB,
			oldConversationCount: 1_240,
			helperBytes: 30 * GIB,
			projects: [
				{
					projectId: "dure",
					displayName: "dure",
					totalBytes: 41 * GIB,
					fileCount: 28_400,
					oldBytes: 30 * GIB,
					oldConversationCount: 720,
					helperBytes: 21 * GIB,
					providers: [
						{
							provider: "claude",
							totalBytes: 38 * GIB,
							fileCount: 27_100,
							oldBytes: 28 * GIB,
							oldConversationCount: 690,
							helperBytes: 21 * GIB,
						},
						{
							provider: "codex",
							totalBytes: 3 * GIB,
							fileCount: 1_300,
							oldBytes: 2 * GIB,
							oldConversationCount: 30,
							helperBytes: 0,
						},
					],
				},
				{
					projectId: "tools",
					displayName: "tools",
					totalBytes: 9 * GIB,
					fileCount: 6_100,
					oldBytes: 4 * GIB,
					oldConversationCount: 180,
					helperBytes: 2 * GIB,
					providers: [
						{
							provider: "claude",
							totalBytes: 7 * GIB,
							fileCount: 5_200,
							oldBytes: 3 * GIB,
							oldConversationCount: 150,
							helperBytes: 2 * GIB,
						},
						{
							provider: "antigravity",
							totalBytes: 2 * GIB,
							fileCount: 900,
							oldBytes: 1 * GIB,
							oldConversationCount: 30,
							helperBytes: 0,
						},
					],
				},
				{
					projectId: "docs",
					displayName: "docs",
					totalBytes: 1 * GIB,
					fileCount: 420,
					oldBytes: 0,
					oldConversationCount: 0,
					helperBytes: 0,
					providers: [
						{
							provider: "claude",
							totalBytes: 1 * GIB,
							fileCount: 420,
							oldBytes: 0,
							oldConversationCount: 0,
							helperBytes: 0,
						},
					],
				},
			],
			other: {
				totalBytes: 21 * GIB,
				fileCount: 14_080,
				oldBytes: 16 * GIB,
				oldConversationCount: 340,
				helperBytes: 7 * GIB,
				providers: [
					{
						provider: "claude",
						totalBytes: 19 * GIB,
						fileCount: 13_200,
						oldBytes: 15 * GIB,
						oldConversationCount: 310,
						helperBytes: 7 * GIB,
					},
					{
						provider: "codex",
						totalBytes: 2 * GIB,
						fileCount: 880,
						oldBytes: 1 * GIB,
						oldConversationCount: 30,
						helperBytes: 0,
					},
				],
			},
			providersWithoutCleanup: ["codex", "antigravity"],
		},
	};
}

function postRemovalReport() {
	return {
		schemaVersion: 1,
		oldCutoffDays: 14,
		retention: {
			claude: {
				present: true,
				cleanupPeriodDays: 30,
				isDefault: true,
				settingsPath: "/Users/dev/.claude/settings.json",
			},
			gemini: {
				present: false,
				enabled: true,
				maxAge: "30d",
				settingsPath: null,
			},
		},
		snapshot: {
			schemaVersion: 1,
			measuredAtMs: NOW - 5_000,
			stoppedEarly: false,
			elapsedMs: 1_900,
			totalBytes: 42 * GIB,
			fileCount: 24_800,
			oldBytes: 20 * GIB,
			oldConversationCount: 521,
			helperBytes: 9 * GIB,
			projects: [
				{
					projectId: "dure",
					displayName: "dure",
					totalBytes: 11 * GIB,
					fileCount: 4_200,
					oldBytes: 0,
					oldConversationCount: 0,
					helperBytes: 0,
					providers: [
						{
							provider: "claude",
							totalBytes: 10 * GIB,
							fileCount: 3_800,
							oldBytes: 0,
							oldConversationCount: 0,
							helperBytes: 0,
						},
						{
							provider: "codex",
							totalBytes: 1 * GIB,
							fileCount: 400,
							oldBytes: 0,
							oldConversationCount: 0,
							helperBytes: 0,
						},
					],
				},
				{
					projectId: "tools",
					displayName: "tools",
					totalBytes: 9 * GIB,
					fileCount: 6_100,
					oldBytes: 4 * GIB,
					oldConversationCount: 180,
					helperBytes: 2 * GIB,
					providers: [
						{
							provider: "claude",
							totalBytes: 7 * GIB,
							fileCount: 5_200,
							oldBytes: 3 * GIB,
							oldConversationCount: 150,
							helperBytes: 2 * GIB,
						},
						{
							provider: "antigravity",
							totalBytes: 2 * GIB,
							fileCount: 900,
							oldBytes: 1 * GIB,
							oldConversationCount: 30,
							helperBytes: 0,
						},
					],
				},
				{
					projectId: "docs",
					displayName: "docs",
					totalBytes: 1 * GIB,
					fileCount: 420,
					oldBytes: 0,
					oldConversationCount: 0,
					helperBytes: 0,
					providers: [
						{
							provider: "claude",
							totalBytes: 1 * GIB,
							fileCount: 420,
							oldBytes: 0,
							oldConversationCount: 0,
							helperBytes: 0,
						},
					],
				},
			],
			other: {
				totalBytes: 21 * GIB,
				fileCount: 14_080,
				oldBytes: 16 * GIB,
				oldConversationCount: 340,
				helperBytes: 7 * GIB,
				providers: [
					{
						provider: "claude",
						totalBytes: 19 * GIB,
						fileCount: 13_200,
						oldBytes: 15 * GIB,
						oldConversationCount: 310,
						helperBytes: 7 * GIB,
					},
					{
						provider: "codex",
						totalBytes: 2 * GIB,
						fileCount: 880,
						oldBytes: 1 * GIB,
						oldConversationCount: 30,
						helperBytes: 0,
					},
				],
			},
			providersWithoutCleanup: ["codex", "antigravity"],
		},
	};
}

const bridge = (
	window as unknown as {
		__TAURI_INTERNALS__: {
			invoke(command: string, args?: Record<string, unknown>): Promise<unknown>;
		};
	}
).__TAURI_INTERNALS__;
const original = bridge.invoke.bind(bridge);
bridge.invoke = async (command, args = {}) => {
	if (
		command === "dure_backend_request" &&
		args.operation === "storage.conversations.inspect"
	) {
		return {
			schemaVersion: 1,
			routeAuthority: authority,
			backendId: authority.backend.id,
			backendGeneration: authority.backend.generation,
			result: reportFor(scene),
		};
	}
	if (
		command === "dure_backend_request" &&
		args.operation === "storage.conversations.remove"
	) {
		return {
			schemaVersion: 1,
			routeAuthority: authority,
			backendId: authority.backend.id,
			backendGeneration: authority.backend.generation,
			result: {
				...postRemovalReport(),
				projectId: "dure",
				removedConversations: 719,
				removedFiles: 24_200,
				freedBytes: 30 * GIB,
				keptConversations: 1,
				remainingConversations: 0,
				unverifiedTerminals: false,
				failedConversations: 0,
				errors: [],
			},
		};
	}
	return original(command, args);
};

function ConversationStorageFixture() {
	useEffect(() => {
		if (scene !== "confirm" && scene !== "removed") return;
		let cancelled = false;
		let clickedRemoveOld = false;
		const step = () => {
			if (cancelled) return;
			const section = document.querySelector('[data-slot="conversation-storage"]');
			if (!section) {
				requestAnimationFrame(step);
				return;
			}
			if (!clickedRemoveOld) {
				const buttons = Array.from(section.querySelectorAll("li button"));
				if (buttons[0] instanceof HTMLButtonElement) {
					clickedRemoveOld = true;
					buttons[0].click();
					if (scene === "removed") requestAnimationFrame(step);
					return;
				}
				requestAnimationFrame(step);
				return;
			}
			if (scene === "removed") {
				const confirmButtons = section.querySelectorAll(
					'[data-slot="inline-confirm"] button',
				);
				const confirm = confirmButtons[confirmButtons.length - 1];
				if (confirm instanceof HTMLButtonElement) {
					confirm.click();
					return;
				}
				requestAnimationFrame(step);
			}
		};
		requestAnimationFrame(step);
		return () => {
			cancelled = true;
		};
	}, []);
	return (
		<TooltipProvider>
			<div className="h-screen overflow-y-auto bg-background p-6">
				<div className="max-w-2xl">
					<ConversationStorageSection />
				</div>
			</div>
		</TooltipProvider>
	);
}

async function render() {
	await ensureLangLoaded(lang);
	setLang(lang);
	document.documentElement.lang = lang;
	const root = document.getElementById("root");
	if (root) createRoot(root).render(<ConversationStorageFixture />);
}
void render();
