// @vitest-environment jsdom

import { cleanup, render, screen } from "@testing-library/react";
import type { Update } from "@tauri-apps/plugin-updater";
import { afterEach, describe, expect, it, vi } from "vitest";
import { UpdateNoticeCard } from "@/components/common/UpdateNoticeCard";
import { setLang, t } from "@/lib/i18n";
import { AppUpdateSession } from "@/lib/platform/appUpdateSession";
import { projectAgentToolingUpdateNotice } from "@/lib/updates/agentToolingUpdateSource";
import { projectProviderCliUpdateNotice } from "@/lib/updates/providerCliUpdateSource";
import {
	performUpdateNoticeAction,
	resetUpdateNotices,
	updateNoticeSnapshot,
} from "@/lib/updates/updateNotice";

vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: vi.fn() }));
vi.mock("@/lib/workspace/window/appRestart", () => ({
	withPreparedAppRestart: vi.fn(),
}));

/** A missing shipped skill: the card asks to review it in Settings. */
function projectAgentTooling() {
	projectAgentToolingUpdateNotice({
		report: {
			cliState: "ok",
			dependencies: [
				{
					id: "dure-skills",
					label: "Dure skills",
					ok: false,
					fixCommand: "dure skills install --global",
					updateCommand: "dure skills update --all --global",
					details: [
						{
							provider: "claude",
							name: "dure-cli",
							state: "missing",
							target: "/home/.claude/skills/dure-cli/SKILL.md",
							fixCommand:
								"dure skills install dure-cli --global --provider claude",
							updateCommand:
								"dure skills update dure-cli --global --provider claude",
						},
					],
				},
			],
		},
		cliInstallStatus: null,
		observed: true,
	});
}

function projectProviderCli() {
	projectProviderCliUpdateNotice({
		updates: [
			{
				provider: "claude",
				installedVersion: "2.1.252",
				latestVersion: "2.1.258",
				plan: null,
				resolvedPath: null,
				docsUrl: "https://docs.anthropic.com/en/docs/claude-code/setup",
			},
		],
		indeterminate: [],
	});
}

function projectAppUpdate() {
	const update = {
		currentVersion: "0.2.118",
		version: "0.2.119",
		close: vi.fn(),
	} as unknown as Update;
	new AppUpdateSession("dure.app", update, vi.fn()).publish();
}

/** The copy a source's card must show, looked up in the language set now. */
interface Copy {
	title: string;
	description?: string;
	impact: string;
	action: string;
}

const SOURCES: {
	source: string;
	project: () => void;
	copy: () => Copy;
}[] = [
	{
		source: "agent tooling",
		project: projectAgentTooling,
		copy: () => ({
			title: t("common.agentToolingInstallRequired"),
			impact: t("updates.agentTooling.reviewInSettings"),
			action: t("common.openSettings"),
		}),
	},
	{
		source: "provider CLI",
		project: projectProviderCli,
		copy: () => ({
			title: t("updates.providerCli.title"),
			impact: t("updates.providerCli.impact"),
			action: t("common.openSettings"),
		}),
	},
	{
		source: "app",
		project: projectAppUpdate,
		copy: () => ({
			title: t("platform.updater.updateAvailable"),
			description: t("platform.updater.versionReady", { version: "0.2.119" }),
			impact: t("platform.updater.downloadImpact"),
			action: t("platform.updater.download"),
		}),
	},
];

afterEach(() => {
	cleanup();
	resetUpdateNotices();
	setLang("ko");
});

describe("UpdateNoticeCard", () => {
	it.each(SOURCES)(
		"draws a $source notice in the language the window switched to after it appeared",
		({ project, copy }) => {
			setLang("en");
			project();
			const english = copy();
			setLang("ko");
			const korean = copy();
			expect(korean.title).not.toBe(english.title);

			// A language switch remounts the window's root, so the card draws again.
			render(<UpdateNoticeCard notice={updateNoticeSnapshot().notices[0]} />);

			expect(screen.getByRole("heading", { name: korean.title })).toBeTruthy();
			if (korean.description)
				expect(screen.getByText(korean.description)).toBeTruthy();
			expect(screen.getByText(korean.impact)).toBeTruthy();
			expect(screen.getByRole("button", { name: korean.action })).toBeTruthy();
		},
	);

	it("re-resolves a failed app update action's error line when the window switches language", async () => {
		setLang("en");
		const update = {
			currentVersion: "0.2.118",
			version: "0.2.119",
			download: vi.fn().mockRejectedValueOnce(new Error("network down")),
			close: vi.fn(),
		} as unknown as Update;
		const session: AppUpdateSession = new AppUpdateSession(
			"dure.app",
			update,
			() => session.advance(),
		);
		session.publish();

		await performUpdateNoticeAction("dure.app");
		const englishError = t("platform.updater.downloadFailed", {
			error: "network down",
		});

		setLang("ko");
		const koreanError = t("platform.updater.downloadFailed", {
			error: "network down",
		});
		expect(koreanError).not.toBe(englishError);

		render(<UpdateNoticeCard notice={updateNoticeSnapshot().notices[0]} />);
		expect(screen.getByRole("alert").textContent).toBe(koreanError);
	});
});
