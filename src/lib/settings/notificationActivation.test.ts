import { readFileSync } from "node:fs";
import { fileURLToPath, URL } from "node:url";
import type { DockviewApi } from "dockview-react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const {
	show,
	unminimize,
	setFocus,
	navigateToPanel,
	notificationActivationTake,
	listenWhenReady,
	unlisten,
} = vi.hoisted(() => ({
	show: vi.fn(),
	unminimize: vi.fn(),
	setFocus: vi.fn(),
	navigateToPanel: vi.fn(),
	notificationActivationTake: vi.fn(),
	listenWhenReady: vi.fn(),
	unlisten: vi.fn(),
}));

vi.mock("@tauri-apps/api/window", () => ({
	getCurrentWindow: () => ({ label: "main", show, unminimize, setFocus }),
}));
vi.mock("@/lib/workspace/dock/panelFocusHandoff", () => ({ navigateToPanel }));
vi.mock("@/lib/ipc/notifications", () => ({
	NOTIFICATION_ACTIVATION_AVAILABLE_EVENT: "notification:activation-available",
	notificationActivationTake,
}));
vi.mock("@/lib/platform/tauriBridge", () => ({ listenWhenReady }));
const openTeamConversation = vi.hoisted(() => vi.fn());
vi.mock("@/lib/team/openTeamConversation", () => ({ openTeamConversation }));
const { openWorkConversation, workPreviewOn } = vi.hoisted(() => ({
	openWorkConversation: vi.fn(),
	workPreviewOn: vi.fn(() => true),
}));
vi.mock("@/lib/work/openWorkConversation", () => ({ openWorkConversation }));
vi.mock("@/lib/work/workPreview", () => ({ workPreviewOn }));

import {
	agentAlertTarget,
	focusNotificationActivation,
	installNotificationActivationHandler,
} from "@/lib/settings/notificationActivation";
import {
	registerDockview,
	unregisterDockview,
} from "@/lib/workspace/dock/dockRegistry";
import { useStore } from "@/store";

const windowPermissions = new Set(
	(
		JSON.parse(
			readFileSync(
				fileURLToPath(
					new URL(
						"../../../src-tauri/capabilities/default.json",
						import.meta.url,
					),
				),
				"utf8",
			),
		) as { permissions?: (string | { identifier: string })[] }
	).permissions?.map((permission) =>
		typeof permission === "string" ? permission : permission.identifier,
	) ?? [],
);

function dockview(panelId: string) {
	return {
		getPanel: (candidate: string) =>
			candidate === panelId ? { id: candidate } : undefined,
	} as unknown as DockviewApi;
}

describe("focusNotificationActivation", () => {
	beforeEach(() => {
		show.mockReset().mockResolvedValue(undefined);
		unminimize.mockReset().mockResolvedValue(undefined);
		setFocus.mockReset().mockResolvedValue(undefined);
		navigateToPanel.mockReset();
		notificationActivationTake.mockReset();
		listenWhenReady.mockReset().mockResolvedValue(unlisten);
		unlisten.mockReset();
	});

	afterEach(() => {
		unregisterDockview("desktop-current", registeredApi);
	});

	const registeredApi = dockview("agent:codex");

	it("authorizes every window command used to restore a notification target", () => {
		expect([...windowPermissions]).toEqual(
			expect.arrayContaining([
				"core:window:allow-show",
				"core:window:allow-hide",
				"core:window:allow-minimize",
				"core:window:allow-unminimize",
				"core:window:allow-set-focus",
			]),
		);
	});

	it("activates the app and focuses the pane's current exact owner", async () => {
		registerDockview("desktop-current", registeredApi);
		useStore.setState({ activeSpaceId: "desktop-other", layouts: {} });

		await expect(
			focusNotificationActivation({
				activationId: "hmux:turn:9",
				target: {
					kind: "pane",
					desktopId: "desktop-at-dispatch",
					panelId: "agent:codex",
				},
			}),
		).resolves.toBe(true);

		expect(show).toHaveBeenCalledTimes(1);
		expect(unminimize).toHaveBeenCalledTimes(1);
		expect(setFocus).toHaveBeenCalledTimes(1);
		expect(navigateToPanel).toHaveBeenCalledWith(
			"desktop-current",
			"agent:codex",
		);
	});

	it("does not guess when the pane no longer has an exact owner", async () => {
		useStore.setState({ activeSpaceId: "desktop-other", layouts: {} });

		await expect(
			focusNotificationActivation({
				activationId: "hmux:turn:10",
				target: {
					kind: "pane",
					desktopId: "desktop-deleted",
					panelId: "agent:gone",
				},
			}),
		).resolves.toBe(false);

		expect(setFocus).not.toHaveBeenCalled();
		expect(navigateToPanel).not.toHaveBeenCalled();
	});

	it("does not consume a route owned by another native window", async () => {
		registerDockview("desktop-current", registeredApi);
		useStore.setState({ activeSpaceId: "desktop-current", layouts: {} });

		await expect(
			focusNotificationActivation({
				activationId: "hmux:turn:other-window",
				target: {
					kind: "pane",
					windowLabel: "win-notification-click-target",
					desktopId: "desktop-current",
					panelId: "agent:codex",
				},
			}),
		).resolves.toBe(false);

		expect(show).not.toHaveBeenCalled();
		expect(navigateToPanel).not.toHaveBeenCalled();
	});

	it("brings the window forward on a team message's conversation", async () => {
		openTeamConversation.mockReset();
		const target = {
			kind: "conversation" as const,
			windowLabel: "win-1-0",
			organization: "org-harbor",
			conversation: "cnv-plans",
			seq: 12,
			thread: 9,
		};
		await expect(
			focusNotificationActivation({ activationId: "team:1", target }),
		).resolves.toBe(true);
		expect(setFocus).toHaveBeenCalledTimes(1);
		expect(openTeamConversation).toHaveBeenCalledWith(target);
		expect(navigateToPanel).not.toHaveBeenCalled();
	});

	describe("an agent's message kept in its Work conversation (#3105)", () => {
		const work = { organization: "org-personal", conversation: "cnv-agent" };
		const kept = {
			kind: "pane" as const,
			windowLabel: "main",
			desktopId: "desktop-current",
			panelId: "agent:codex",
			work,
		};

		beforeEach(() => {
			openWorkConversation.mockReset();
			workPreviewOn.mockReset().mockReturnValue(true);
			registerDockview("desktop-current", registeredApi);
			useStore.setState({ activeSpaceId: "desktop-current", layouts: {} });
		});

		it("opens the conversation in Work instead of the pane", async () => {
			await expect(
				focusNotificationActivation({ activationId: "notify:1", target: kept }),
			).resolves.toBe(true);
			expect(setFocus).toHaveBeenCalledTimes(1);
			expect(openWorkConversation).toHaveBeenCalledWith(work);
			expect(navigateToPanel).not.toHaveBeenCalled();
		});

		it("opens the pane while Work shows the old screen", async () => {
			workPreviewOn.mockReturnValue(false);
			await expect(
				focusNotificationActivation({ activationId: "notify:2", target: kept }),
			).resolves.toBe(true);
			expect(openWorkConversation).not.toHaveBeenCalled();
			expect(navigateToPanel).toHaveBeenCalledWith(
				"desktop-current",
				"agent:codex",
			);
		});

		it("is left to the pane's own window", async () => {
			await expect(
				focusNotificationActivation({
					activationId: "notify:3",
					target: { ...kept, windowLabel: "win-1-0" },
				}),
			).resolves.toBe(false);
			expect(openWorkConversation).not.toHaveBeenCalled();
			expect(show).not.toHaveBeenCalled();
		});

		it("opens the conversation of an agent with no pane", async () => {
			await expect(
				focusNotificationActivation({
					activationId: "notify:4",
					target: { kind: "work", ...work },
				}),
			).resolves.toBe(true);
			expect(setFocus).toHaveBeenCalledTimes(1);
			expect(openWorkConversation).toHaveBeenCalledWith({ kind: "work", ...work });
		});
	});

	it("installs the wake listener before draining a cold-start activation", async () => {
		registerDockview("desktop-current", registeredApi);
		useStore.setState({ activeSpaceId: "desktop-other", layouts: {} });
		notificationActivationTake
			.mockResolvedValueOnce({
				activationId: "hmux:turn:cold",
				target: {
					kind: "pane",
					desktopId: "desktop-current",
					panelId: "agent:codex",
				},
			})
			.mockResolvedValueOnce(null);

		const dispose = installNotificationActivationHandler();

		await vi.waitFor(() => {
			expect(navigateToPanel).toHaveBeenCalledWith(
				"desktop-current",
				"agent:codex",
			);
		});
		expect(listenWhenReady.mock.invocationCallOrder[0]).toBeLessThan(
			notificationActivationTake.mock.invocationCallOrder[0],
		);

		dispose();
		expect(unlisten).toHaveBeenCalledTimes(1);
	});
});

describe("notification activation wiring", () => {
	it("takes clicks on alerts in every full window, for the window's whole life", () => {
		const app = readFileSync(
			fileURLToPath(new URL("../../App.tsx", import.meta.url)),
			"utf8",
		);
		// A full window only: an orphaned team message's click goes to the
		// window that asks next, and it must be one that can show Channels.
		expect(app).toMatch(
			/\n\s+useEffect\(\(\) => \{\n\s+if \(!isFullWindow\(\)\) return;\n\s+return installNotificationActivationHandler\(\);\n\s+\}, \[\]\);\n/,
		);
		expect(app.match(/installNotificationActivationHandler\(/g)).toHaveLength(
			1,
		);
	});
});

describe("agentAlertTarget", () => {
	const pane = { desktopId: "space-1", panelId: "agent:codex" };
	const kept = { organization: "org-personal", conversation: "cnv-agent", thread: 3 };

	it("names the pane alone for what is not kept in a conversation", () => {
		expect(agentAlertTarget({ pane, windowLabel: "main", workShown: true })).toEqual({
			kind: "pane",
			...pane,
			windowLabel: "main",
		});
		expect(agentAlertTarget({ windowLabel: "main", workShown: true })).toBeUndefined();
	});

	it("puts the Work conversation beside the pane, or alone with no pane", () => {
		const work = { organization: "org-personal", conversation: "cnv-agent" };
		expect(agentAlertTarget({ pane, kept, windowLabel: "main", workShown: true })).toEqual({
			kind: "pane",
			...pane,
			windowLabel: "main",
			work,
		});
		expect(agentAlertTarget({ kept, windowLabel: "win-1-0", workShown: true })).toEqual({
			kind: "work",
			...work,
			windowLabel: "win-1-0",
		});
	});

	it("names no conversation while Work shows the old screen", () => {
		expect(agentAlertTarget({ pane, kept, windowLabel: "main", workShown: false })).toEqual({
			kind: "pane",
			...pane,
			windowLabel: "main",
		});
		expect(agentAlertTarget({ kept, windowLabel: "main", workShown: false })).toBeUndefined();
	});
});
