import React, { type ComponentProps, type ReactNode } from "react";
import ReactDOM from "@/lib/platform/reactDomClient";
import App from "./App";
import { AppErrorBoundary, RenderFailure } from "./components/AppErrorBoundary";
import { WindowContentPainted } from "./components/workspace/WindowContentPainted";
import { WindowMotion } from "./components/workspace/WindowMotion";
import "dockview-react/dist/styles/dockview.css";
import "./index.css";
import { startCliServer } from "@/lib/cli/cliServer";
import { t } from "@/lib/i18n";
import { consumeClientStorageDamageRecovery } from "@/lib/persistence/clientStorage";
import { reportPersistenceStatus } from "@/lib/persistence/persistenceStatus";
import { removeRetiredInteractionInboxProjection } from "@/lib/persistence/persistStorage";
import { autoReloadForStaleModule } from "@/lib/platform/staleModuleReload";
import { showErrorToast } from "@/lib/toast";
import { installWebViewMenuRule } from "@/lib/ui/webViewMenu";
import { installWindowPerformanceReporter } from "@/lib/workspace/performance/windowPerformanceReporter";
import { installAppRestartParticipant } from "@/lib/workspace/window/appRestart";
import { startSpaceWindowActions } from "@/lib/workspace/window/spaceWindowActions";
import { currentWindowRole } from "@/lib/workspace/window/windowRole";
import { installQa } from "./qa";
import { TeamSpaceRoot } from "@/components/team/TeamSpaceRoot";

// The window this entry renders: main/desktop run the workspace App; the
// others mount a focused root without the sidebar and Space chrome.
const windowRole = currentWindowRole();
// The quick message box (#3098) reaches no backend and keeps nothing: none of
// a full window's services start there, and it writes nothing to storage.
const quickMessageBox = windowRole.kind === "quickMessage";
const inFullWindows = <T,>(start: () => Promise<T>): Promise<T | undefined> =>
	quickMessageBox ? Promise.resolve(undefined) : start();

if (!quickMessageBox) {
	removeRetiredInteractionInboxProjection();
	const damageRecovery = consumeClientStorageDamageRecovery();
	if (damageRecovery) {
		const message =
			damageRecovery.backupRestored && damageRecovery.snapshotFileName
				? t("persistence.recovery.databaseRestoredFromBackup", {
						quarantine: damageRecovery.quarantineFileName,
						snapshot: damageRecovery.snapshotFileName,
					})
				: t("persistence.recovery.databaseResetNoBackup", {
						quarantine: damageRecovery.quarantineFileName,
					});
		reportPersistenceStatus("error", message);
		showErrorToast(message);
	}
}
// A development build keeps the web view's menu, for Inspect Element.
if (!import.meta.env.DEV) installWebViewMenuRule();
if (!quickMessageBox) installQa();
const restartParticipant = inFullWindows(installAppRestartParticipant).catch((error) => {
	console.error("[app-restart] window preparation unavailable", error);
	return undefined;
});
// Only the window of a Space that is in its own window is asked to act there.
const spaceWindowActions = (
	windowRole.kind === "popout"
		? startSpaceWindowActions(windowRole.desktopId)
		: Promise.resolve(undefined)
).catch((error) => {
	console.error("[space-window] actions unavailable", error);
	return undefined;
});
const cliServer = inFullWindows(() =>
	import.meta.env.DEV &&
	new URLSearchParams(location.search).has("qaPaneAppRestart")
		? import("./qa/paneAppRestart").then((probe) =>
				startCliServer(probe.claimPaneAppRestartRequest),
			)
		: startCliServer(),
).catch((error) => {
	console.error("[cli] server failed", error);
	return undefined;
});
const windowPerformanceReporter = inFullWindows(installWindowPerformanceReporter);
windowPerformanceReporter.catch((error) =>
	console.error("[performance] window reporter failed", error),
);
if (import.meta.hot) {
	import.meta.hot.dispose(() => {
		void restartParticipant.then((stop) => stop?.());
		void spaceWindowActions.then((stop) => stop?.());
		void cliServer.then((stop) => stop?.());
		void windowPerformanceReporter.then((stop) => stop?.());
	});
}

// 배포·재설치 뒤 vite 모듈 그래프가 바뀌면 떠 있던 페이지의 lazy 청크
// import가 옛 URL로 죽는다 — Refresh를 시키는 대신 쿨다운 안에서 1회 자동
// 리로드한다(설정 다이얼로그 등 lazy 표면의 "module script failed" 제보).
window.addEventListener("unhandledrejection", (event) => {
	const reason = event.reason as { message?: string } | undefined;
	if (autoReloadForStaleModule(reason ?? {})) event.preventDefault();
});
window.addEventListener("error", (event) => {
	autoReloadForStaleModule({ message: event.message });
});

const root = ReactDOM.createRoot(
	document.getElementById("root") as HTMLElement,
);

// 엔트리 청크 import가 실패하면(vite 재시작 창 등) render가 아예 호출되지 않아
// 흰 화면이 된다 — 실패를 잡아 새로고침 가능한 화면이라도 그린다.
const renderEntryFailure = (
	error: unknown,
	surface:
		| "main"
		| "diff-window"
		| "session-window"
		| "source-control-window"
		| "popout-window"
		| "presentation-window"
		| "quick-message-window" = "main",
) => {
	console.error("[main] entry import failed", error);
	root.render(
		<>
			<RenderFailure boundary="entry" error={error} surface={surface} />
			<WindowContentPainted />
		</>,
	);
};
type AuxiliaryWindowRoot = NonNullable<
	ComponentProps<typeof AppErrorBoundary>["label"]
>;
// The focused roots main.tsx mounts instead of the workspace App. Their own
// first paint ends the window's boot; the App's workspace announces its own.
const renderAuxiliaryWindowRoot = (
	label: Exclude<AuxiliaryWindowRoot, "app">,
	content: ReactNode,
) =>
	root.render(
		<React.StrictMode>
			<AppErrorBoundary label={label}>
				<WindowMotion>{content}</WindowMotion>
			</AppErrorBoundary>
			<WindowContentPainted />
		</React.StrictMode>,
	);
const qaParams = new URLSearchParams(location.search);
const windowFocusQa =
	import.meta.env.DEV &&
	(qaParams.has("qaWindowSmoke") || qaParams.has("qaWindowSmokeController"));
const largeViewQa =
	import.meta.env.DEV &&
	qaParams.has("qaLargeView") &&
	windowRole.kind === "sessionWindow";
const notificationClickQa =
	qaParams.has("qaNotificationClick") &&
	(import.meta.env.VITE_DURE_NOTIFICATION_CLICK_QA === "1" ||
		import.meta.env.DEV);
const workspacePerformanceQa =
	import.meta.env.DEV &&
	import.meta.env.VITE_DURE_WORKSPACE_PERFORMANCE_QA === "1" &&
	qaParams.has("qaWorkspacePerformance");
const imePreeditQa =
	import.meta.env.DEV &&
	import.meta.env.VITE_DURE_IME_PREEDIT_QA === "1" &&
	qaParams.has("qaImePreedit");
// DockviewReact creates its imperative layout and React portal bridge in a
// mount effect. Root StrictMode replays that effect in development, disposing
// and rebuilding every restored pane before the first paint. Keep the main
// workspace root single-pass; focused auxiliary roots retain StrictMode below.
const renderAppRoot = () =>
	root.render(
		<AppErrorBoundary label="app">
			<WindowMotion
				always={import.meta.env.DEV && qaParams.has("qaAgentStatusMarks")}
			>
				<TeamSpaceRoot>
					<App />
				</TeamSpaceRoot>
			</WindowMotion>
		</AppErrorBoundary>,
	);
if (import.meta.env.DEV) {
	void import("./qa/qaProbeRegistry").then(({ dispatchQaUrlProbes }) => {
		dispatchQaUrlProbes(qaParams, {
			windowRoleKind: windowRole.kind,
			cliServer,
			restartParticipant,
		});
	});
}

if (quickMessageBox) {
	import("./components/quickMessage/QuickMessageRoot")
		.then(({ QuickMessageRoot }) => {
			renderAuxiliaryWindowRoot("quick-message-window", <QuickMessageRoot />);
		})
		.catch((error) => renderEntryFailure(error, "quick-message-window"));
} else if (import.meta.env.DEV && qaParams.has("qaProjectRepository")) {
	void import("./qa/projectRepository").then(({ runProjectRepositoryFixture }) =>
		runProjectRepositoryFixture(root, qaParams.get("qaProjectRepository")!),
	).catch(renderEntryFailure);
} else if (import.meta.env.DEV && qaParams.has("qaAgentPanePlacement")) {
	import("./qa/agentPanePlacement")
		.then(({ runAgentPanePlacementFixture }) =>
			runAgentPanePlacementFixture(
				document.getElementById("root")!,
				qaParams.get("qaAgentPanePlacement")!,
			),
		)
		.catch((error) => renderEntryFailure(error));
} else if (
	import.meta.env.DEV &&
	import.meta.env.VITE_DURE_PANE_FOCUS_HISTORY_QA === "1" &&
	qaParams.has("qaPaneFocusHistory")
) {
	import("./qa/paneFocusHistory")
		.then(({ PaneFocusHistoryQaRoot }) =>
			root.render(<PaneFocusHistoryQaRoot />),
		)
		.catch((error) => renderEntryFailure(error));
} else if (
	import.meta.env.DEV &&
	import.meta.env.VITE_DURE_BROWSER_RUNTIME_QA === "1" &&
	qaParams.has("qaBrowserRuntime")
) {
	import("./qa/browserRuntime")
		.then(({ BrowserRuntimeQaRoot }) => root.render(<BrowserRuntimeQaRoot />))
		.catch((error) => renderEntryFailure(error));
} else if (imePreeditQa) {
	import("./qa/imePreedit")
		.then(({ ImePreeditQaRoot }) => {
			root.render(
				<AppErrorBoundary label="app">
					<ImePreeditQaRoot />
				</AppErrorBoundary>,
			);
		})
		.catch((error) => renderEntryFailure(error));
} else if (notificationClickQa) {
	import("./qa/notificationClick")
		.then(({ NotificationClickQaRoot }) => {
			root.render(<NotificationClickQaRoot />);
		})
		.catch((error) => renderEntryFailure(error));
} else if (largeViewQa && windowRole.kind === "sessionWindow") {
	import("./qa/hmuxWindowFocusRoots")
		.then(({ HmuxLargeViewQaRoot }) => {
			root.render(
				<AppErrorBoundary label="session-window">
					<HmuxLargeViewQaRoot
						agentId={windowRole.agentId}
						sourceWindowLabel={windowRole.source.windowLabel}
						sourcePaneOwnerId={windowRole.source.paneOwnerId}
					/>
				</AppErrorBoundary>,
			);
		})
		.catch((error) => renderEntryFailure(error, "session-window"));
} else if (import.meta.env.DEV && qaParams.has("qaWebviewDiagnostics")) {
	import("./qa/webviewDiagnostics")
		.then(({ WebviewDiagnosticsQaRoot }) => root.render(<WebviewDiagnosticsQaRoot />))
		.catch((error) => renderEntryFailure(error));
} else if (import.meta.env.DEV && qaParams.has("qaWebviewRealm")) {
	import("./qa/webviewRealm")
		.then(({ WebviewRealmQaRoot }) => root.render(<WebviewRealmQaRoot />))
		.catch((error) => renderEntryFailure(error));
} else if (import.meta.env.DEV && qaParams.has("qaDesktopTabReorder")) {
	import("./qa/desktopTabReorder")
		.then(({ DesktopTabReorderQaRoot }) => root.render(<DesktopTabReorderQaRoot />))
		.catch((error) => renderEntryFailure(error));
} else if (import.meta.env.DEV && qaParams.has("qaSpacesPaneMove")) {
	import("./qa/spacesPaneMove")
		.then(({ SpacesPaneMoveQaRoot }) => root.render(<SpacesPaneMoveQaRoot />))
		.catch((error) => renderEntryFailure(error));
} else if (import.meta.env.DEV && qaParams.has("qaTeamChannels")) {
	Promise.all([import("./qa/teamChannels"), import("./qa/teamChannelsFixture")])
		.then(([{ TeamChannelsQaRoot }, { teamChannelsScenario }]) =>
			root.render(
				<TeamChannelsQaRoot
					scenario={teamChannelsScenario(qaParams.get("qaTeamChannels"))}
				/>,
			),
		)
		.catch((error) => renderEntryFailure(error));
} else if (import.meta.env.DEV && qaParams.has("qaTeamFlows")) {
	Promise.all([import("./qa/teamFlows"), import("./qa/teamFlowsFixture")])
		.then(([{ TeamFlowsQaRoot }, { teamFlowsSeed }]) =>
			root.render(
				<TeamFlowsQaRoot
					seed={teamFlowsSeed(qaParams.get("qaTeamFlows"))}
					dialog={qaParams.get("dialog")}
					settings={qaParams.get("settings")}
					notice={qaParams.get("notice")}
				/>,
			),
		)
		.catch((error) => renderEntryFailure(error));
} else if (import.meta.env.DEV && qaParams.has("qaRepositoryQuickStart")) {
	import("./qa/repositoryQuickStart")
		.then(({ RepositoryQuickStartQaRoot }) =>
			root.render(<RepositoryQuickStartQaRoot />),
		)
		.catch((error) => renderEntryFailure(error));
} else if (windowFocusQa) {
	import("./qa/hmuxWindowFocusRoots")
		.then(({ HmuxWindowFocusQaRoot }) => {
			root.render(<HmuxWindowFocusQaRoot />);
		})
		.catch((error) => renderEntryFailure(error));
} else if (
	windowRole.kind === "panel" &&
	windowRole.panel === "source-control"
) {
	import("./components/scm/SourceControlWindow")
		.then(({ SourceControlWindowRoot }) => {
			renderAuxiliaryWindowRoot(
				"source-control-window",
				<SourceControlWindowRoot />,
			);
		})
		.catch((error) => renderEntryFailure(error, "source-control-window"));
} else if (
	windowRole.kind === "panel" &&
	windowRole.panel === "presentation"
) {
	import("./components/files/FilePresentationWindow")
		.then(({ FilePresentationWindowRoot }) => {
			renderAuxiliaryWindowRoot(
				"presentation-window",
				<FilePresentationWindowRoot />,
			);
		})
		.catch((error) => renderEntryFailure(error, "presentation-window"));
} else if (windowRole.kind === "popout") {
	import("./components/workspace/PopoutWindow")
		.then(({ PopoutWindowRoot }) => {
			renderAuxiliaryWindowRoot(
				"popout-window",
				<PopoutWindowRoot desktopId={windowRole.desktopId} />,
			);
		})
		.catch((error) => renderEntryFailure(error, "popout-window"));
} else if (
	import.meta.env.DEV &&
	windowRole.kind === "sessionWindow" &&
	qaParams.has("qaChatLargeWindow")
) {
	Promise.all([
		import("./qa/chatLargeWindow"),
		import("./components/workspace/AgentSessionWindow"),
	])
		.then(([qa, { AgentSessionWindowRoot }]) => {
			qa.prepareChatLargeWindowQa(windowRole.source.windowLabel);
			renderAuxiliaryWindowRoot(
				"session-window",
				<AgentSessionWindowRoot
					agentId={windowRole.agentId}
					sourceWindowLabel={windowRole.source.windowLabel}
					sourcePaneOwnerId={windowRole.source.paneOwnerId}
				/>,
			);
		})
		.catch((error) => renderEntryFailure(error, "session-window"));
} else if (windowRole.kind === "sessionWindow") {
	import("./components/workspace/AgentSessionWindow")
		.then(({ AgentSessionWindowRoot }) => {
			renderAuxiliaryWindowRoot(
				"session-window",
				<AgentSessionWindowRoot
					agentId={windowRole.agentId}
					sourceWindowLabel={windowRole.source.windowLabel}
					sourcePaneOwnerId={windowRole.source.paneOwnerId}
				/>,
			);
		})
		.catch((error) => renderEntryFailure(error, "session-window"));
} else if (windowRole.kind === "diff") {
	import("./components/scm/DiffWindow")
		.then(({ DiffWindowRoot }) => {
			renderAuxiliaryWindowRoot(
				"diff-window",
				<DiffWindowRoot agentId={windowRole.agentId} />,
			);
		})
		.catch((error) => renderEntryFailure(error, "diff-window"));
} else if (
	import.meta.env.DEV &&
	qaParams.has("qaSshRegistration") &&
	import.meta.env.VITE_DURE_SSH_REGISTRATION_QA_RUN_ID
) {
	import("./qa/sshRegistrationRecovery")
		.then(async (probe) => {
			const setup = await probe.prepareSshRegistrationQa();
			try {
				renderAppRoot();
				if (!(await cliServer))
					throw new Error("SSH registration QA requires CLI observers");
				await setup.run();
			} finally {
				setup.release();
			}
		})
		.catch((error) => renderEntryFailure(error));
} else if (workspacePerformanceQa) {
	import("./qa/workspacePerformance/run")
		.then(async (performanceQa) => {
			let setup:
				| Awaited<
						ReturnType<typeof performanceQa.prepareWorkspacePerformanceQa>
				  >
				| undefined;
			try {
				setup = await performanceQa.prepareWorkspacePerformanceQa();
				renderAppRoot();
				performanceQa.startWorkspacePerformanceQa(setup);
			} catch (error) {
				let failure = error;
				if (setup) {
					try {
						await setup.release();
					} catch (cleanupError) {
						failure = new performanceQa.WorkspacePerformanceCleanupError(
							"workspace performance render compensation failed",
							error,
							cleanupError,
						);
					}
				}
				performanceQa.failWorkspacePerformanceQa("setup", failure);
				throw failure;
			}
		})
		.catch((error) => renderEntryFailure(error));
} else {
	renderAppRoot();
	// ⌥⇧N — every floating notice at once, drawn in place by the real
	// components, for judging the family as one. Dev only.
	if (import.meta.env.DEV) {
		void import("./qa/noticeShowcase").then((showcase) =>
			showcase.installNoticeShowcase(),
		);
	}
}
