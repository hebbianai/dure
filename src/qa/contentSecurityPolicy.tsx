// The desktop Content Security Policy walk-through (#1393): each surface the
// policy must not break, opened through the app's own code in the real
// WKWebView and captured in light and dark by
// scripts/qa/content-security-policy-client.mjs. The dev server sends the
// policy with a report endpoint, so a violation in any window or frame lands
// in the QA log. The probe ends with two deliberate violations the client must
// find there: a quiet log then shows the policy held, not that nothing listened.

import { createRoot } from "react-dom/client";
import { AgentChatSurface } from "@/components/agents/chat/AgentChatSurface";
import { useChatContentTypography } from "@/components/agents/chat/useChatContentTypography";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationContract";
import { requestFeedback } from "@/lib/feedback/feedbackActivation";
import { openFileViewerOn } from "@/lib/files/fileViewerPane";
import { t } from "@/lib/i18n";
import { homeDir } from "@/lib/ipc";
import { readFile } from "@/lib/ipc/files";
import { qaLog } from "@/lib/qa/qaLog";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { openBrowserPanelOn } from "@/lib/workspace/dock/openBrowserPanel";
import { openGitPanel } from "@/lib/workspace/dock/openScmPanel";
import { getDockview } from "@/lib/workspace/dock/dockRegistry";
import { openTerminal } from "@/lib/workspace/dock/terminalOpen";
import { qaChatSessionView } from "@/qa/chatSessionViewFixture";
import { capturePhases, check, dismissNotices, waitFor } from "@/qa/probeSteps";
import { durableAppStorage, useStore } from "@/store";

const PREFIX = "content-security-policy";

/** What content-security-policy-home-setup.mjs wrote. */
interface Fixture {
	repo: string;
	files: Record<"markdown" | "image" | "html" | "pdf" | "mockup", string> & {
		video?: string;
	};
}

const loaded = (image: HTMLImageElement | null | undefined) =>
	Boolean(image?.complete && image.naturalWidth > 0);

function frameDocument(title: string) {
	return document.querySelector<HTMLIFrameElement>(
		`iframe[title=${JSON.stringify(title)}]`,
	)?.contentDocument;
}

/** Waits until `ready` holds, closing the first-run notices meanwhile. */
const shown = (message: string, ready: () => boolean) =>
	waitFor(message, () => {
		dismissNotices();
		return ready();
	}, 120_000);

/** Closes an open dialog the way Escape does, and waits until it is gone. */
async function closeDialogs() {
	await waitFor("A dialog did not close", () => {
		if (!document.querySelector('[role="dialog"]')) return true;
		document.dispatchEvent(
			new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
		);
		return false;
	});
}

/** A Chat answer with each Markdown form the transcript renders, including a
 * remote image it never fetches. */
function chatRows(): AgentTimelineRowV1[] {
	const bodies: AgentTimelineRowV1["item"]["body"][] = [
		{ type: "lifecycle", state: "turn_started", detail: null },
		{
			type: "message",
			role: "user",
			markdown: "Does the policy keep the transcript working?",
		},
		{
			type: "message",
			role: "assistant",
			markdown: [
				"Yes. The transcript renders **Markdown**, `code` and lists:",
				"",
				"- scripts only from the app",
				"- no `eval`",
				"",
				"```ts",
				"const policy = \"script-src 'self'\";",
				"```",
				"",
				"![Remote chart](https://images.example.com/chart.png)",
				"",
				"See [the issue](https://github.com/hebbianai/dure/issues/1393).",
			].join("\n"),
		},
		{ type: "lifecycle", state: "turn_completed", detail: null },
	];
	return bodies.map((body, index) => ({
		cursor: { epoch: "qa-timeline", sequence: index + 1 },
		item: {
			itemId: `qa-csp-${index + 1}`,
			turnId: "qa-csp-turn",
			clientMessageId: "qa-csp-message",
			providerMessageId: null,
			createdAtMs: index * 2_000,
			body,
		},
	}));
}

function ChatSurface() {
	const typography = useChatContentTypography();
	return (
		<div
			data-qa-content-security-policy-chat
			className="fixed inset-0 z-[2147483647] flex flex-col"
			style={{ background: typography.background }}
		>
			<AgentChatSurface
				session={qaChatSessionView({
					identity: {
						agentId: "qa-csp-chat",
						backendProfileId: "local",
						interactionSessionId: "qa-csp-chat-conversation",
					},
					rows: chatRows(),
				})}
				typography={typography}
			/>
		</div>
	);
}

/** Violations the client expects, after the walk-through. */
function violateDeliberately() {
	const image = new Image();
	image.src = "https://csp-control.invalid/blocked.png";
	try {
		// biome-ignore lint/security/noGlobalEval: the deliberate violation
		eval("1");
		return { evalBlocked: false };
	} catch (error) {
		return { evalBlocked: error instanceof EvalError };
	}
}

/** A cold dev server optimizes a dependency the first time a page meets it,
 * then reloads the page. Meeting the walk's lazy surfaces first puts those
 * reloads before the client's go instead of in the middle of the walk. */
function meetLazySurfaces() {
	return Promise.all([
		import("@/components/files/FileViewerPanel"),
		import("@/components/panels/MockupPanel"),
		import("@/components/panels/GitPanel"),
		import("@/components/panels/BrowserPanel"),
		import("@/components/settings/SettingsDialog"),
		import("@/components/feedback/FeedbackDialog"),
	]);
}

async function run(report: (phase: string, facts?: object) => void) {
	const home = await homeDir();
	check(
		home.includes("/dure-content-security-policy.") && home.endsWith("/home"),
		"Content Security Policy QA escaped its disposable HOME",
	);
	const fixture = JSON.parse(
		(await readFile(`${home}/content-security-policy-fixture.json`)).content,
	) as Fixture;
	await waitFor("The store did not hydrate", () =>
		useStore.persist.hasHydrated(),
	);
	await waitFor(
		"The workspace did not mount",
		() => Boolean(getDockview(useStore.getState().activeSpaceId)),
		60_000,
	);
	useStore.setState((state) => ({
		notifyPrefs: { ...state.notifyPrefs, enabled: false, appIconBadge: false },
	}));
	useStore.getState().setUiPrefs({ onboardingDismissed: true });
	await durableAppStorage.flush();
	// A fresh window opens on Work; the panes live in the Space.
	useWindowSidebarStore.getState().setTab("spaces");
	await meetLazySurfaces();
	const spaceId = useStore.getState().activeSpaceId;
	const api = () => {
		const mounted = getDockview(spaceId);
		check(mounted, "The workspace unmounted");
		return mounted;
	};
	const openFile = (path: string) =>
		openFileViewerOn(api(), { path, source: "local" });
	const chat = document.createElement("div");
	const chatRoot = createRoot(chat);
	/** Each phase starts from the workspace: no dialog, no Chat overlay. */
	const surface = (open: () => unknown, message: string, ready: () => boolean) =>
		async () => {
			await closeDialogs();
			if (chat.isConnected) {
				chatRoot.render(null);
				chat.remove();
			}
			await open();
			await shown(message, ready);
		};

	const phases = [
		{
			name: "markdown",
			show: surface(
				() => openFile(fixture.files.markdown),
				"The Markdown page did not render",
				() =>
					Boolean(
						loaded(document.querySelector<HTMLImageElement>('img[alt="Usage chart"]')) &&
							document.querySelector(
								`button[aria-label=${JSON.stringify(t("common.openRemoteImage"))}]`,
							),
					),
			),
			facts: () => ({
				image: document
					.querySelector<HTMLImageElement>('img[alt="Usage chart"]')
					?.src.slice(0, 22),
				remoteImages: document.querySelectorAll('img[src^="http"]').length,
			}),
		},
		{
			name: "html",
			show: surface(
				() => openFile(fixture.files.html),
				"The HTML preview did not apply its inline styles",
				() => {
					const heading = frameDocument("report.html")?.querySelector("h1");
					return Boolean(
						heading &&
							getComputedStyle(heading).color === "rgb(64, 112, 220)" &&
							loaded(frameDocument("report.html")?.querySelector("img")),
					);
				},
			),
			facts: () => ({
				scriptRan: frameDocument("report.html")?.body.dataset.ran ?? null,
			}),
		},
		{
			name: "image",
			show: surface(
				() => openFile(fixture.files.image),
				"The image did not load",
				() => loaded(document.querySelector<HTMLImageElement>('img[alt="chart.png"]')),
			),
			facts: () => ({}),
		},
		...(fixture.files.video
			? [
					{
						name: "video",
						show: surface(
							() => openFile(fixture.files.video as string),
							"The video did not load its metadata",
							() =>
								(document.querySelector("video")?.readyState ?? 0) >=
								HTMLMediaElement.HAVE_METADATA,
						),
						facts: () => ({
							duration: document.querySelector("video")?.duration ?? null,
						}),
					},
				]
			: []),
		{
			// The page holds nothing a script can read; the client counts its
			// mark's pixels in the capture.
			name: "pdf",
			show: surface(
				() => openFile(fixture.files.pdf),
				"The PDF frame did not load the file from a blob URL",
				() => {
					const frame = document.querySelector<HTMLIFrameElement>(
						'iframe[title="brief.pdf"]',
					);
					return Boolean(
						frame?.src.startsWith("blob:") &&
							frame.contentDocument?.contentType === "application/pdf",
					);
				},
			),
			facts: () => ({}),
		},
		{
			name: "mockup",
			show: surface(
				() => openFile(fixture.files.mockup),
				"The mockup did not render",
				() =>
					Boolean(
						frameDocument("Card · default")?.body?.textContent?.includes(
							"Mockup card",
						),
					),
			),
			facts: () => ({}),
		},
		{
			name: "terminal",
			show: surface(
				() =>
					document.querySelector("[data-terminal-run]")
						? undefined
						: openTerminal(api(), { kind: "local", cwd: fixture.repo }),
				"The terminal drew no text",
				() =>
					Array.from(document.querySelectorAll("[data-terminal-run]")).some(
						(run) => run.textContent?.trim(),
					),
			),
			facts: () => ({}),
		},
		{
			name: "browser",
			show: surface(
				() => openBrowserPanelOn(api(), ""),
				"The browser pane did not render",
				() =>
					Boolean(
						document.querySelector(
							`input[aria-label=${JSON.stringify(t("panels.browser.address"))}]`,
						),
					),
			),
			facts: () => ({}),
		},
		{
			name: "source-control",
			show: surface(
				() =>
					openGitPanel(spaceId, {
						path: fixture.repo,
						kind: "local",
						name: "Walk-through",
					}),
				"Source Control did not list the change",
				() => Boolean(document.body.textContent?.includes("CHANGELOG.md")),
			),
			facts: () => ({}),
		},
		{
			name: "chat",
			show: surface(
				() => {
					document.body.append(chat);
					chatRoot.render(<ChatSurface />);
				},
				"The Chat answer did not render",
				() =>
					Boolean(
						document
							.querySelector("[data-qa-content-security-policy-chat] [role=log]")
							?.textContent?.includes("See the issue"),
					),
			),
			facts: () => ({}),
		},
		{
			name: "settings",
			show: surface(
				() => openSettingsPage(),
				"Settings did not open",
				() => Boolean(document.querySelector('[role="dialog"]')),
			),
			facts: () => ({}),
		},
		{
			name: "feedback",
			show: surface(
				() => requestFeedback(),
				"The feedback dialog did not open",
				() =>
					Boolean(
						document
							.querySelector('[role="dialog"]')
							?.textContent?.includes(t("feedback.dialog.title")),
					),
			),
			facts: () => ({}),
		},
	];
	await capturePhases(home, PREFIX, report, phases);
	await closeDialogs();
	report("controls", violateDeliberately());
}

export async function runContentSecurityPolicyProbe() {
	const proof = new URLSearchParams(location.search).get(
		"qaContentSecurityPolicy",
	);
	if (!import.meta.env.DEV || !proof) return;
	const report = (phase: string, facts: object = {}) =>
		qaLog(`${PREFIX}-${phase}`, { proof, ...facts });
	try {
		await run(report);
	} catch (error) {
		report("failed", {
			error: error instanceof Error ? error.message : String(error),
		});
	}
}
