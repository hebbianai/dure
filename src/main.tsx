import "@/lib/platform/installNativeWebviewDiagnostics";
import React, { type ComponentProps, type ReactNode } from "react";
import ReactDOM from "@/lib/platform/reactDomClient";
import App from "./App";
import { AppErrorBoundary, RenderFailure } from "./components/AppErrorBoundary";
import { WindowContentPainted } from "./components/workspace/WindowContentPainted";
import { WindowMotion } from "./components/workspace/WindowMotion";
import "dockview-react/dist/styles/dockview.css";
import "./index.css";
import { startCliServer } from "@/lib/cli/cliServer";
import { removeRetiredInteractionInboxProjection } from "@/lib/persistence/persistStorage";
import { autoReloadForStaleModule } from "@/lib/platform/staleModuleReload";
import { markMissingBackdropBlur } from "@/lib/theme/backdropBlur";
import { installWindowPerformanceReporter } from "@/lib/workspace/performance/windowPerformanceReporter";
import { installAppRestartParticipant } from "@/lib/workspace/window/appRestart";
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

if (!quickMessageBox) removeRetiredInteractionInboxProjection();
void markMissingBackdropBlur();
if (!quickMessageBox) installQa();
const restartParticipant = inFullWindows(installAppRestartParticipant).catch((error) => {
	console.error("[app-restart] window preparation unavailable", error);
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
// Design Mode B단계 실기 프로브 — qa.autorun에 designmode가 있을 때만 돈다.
if (import.meta.env.DEV) {
	if (qaParams.has("qaWorkViewFolds")) {
		void import("./qa/workViewFolds").then((probe) =>
			probe.runWorkViewFoldsProbe(),
		);
	}
	if (qaParams.has("qaWorkViewPicks")) {
		void import("./qa/workViewPicks").then((probe) =>
			probe.runWorkViewPicksProbe(),
		);
	}
	if (qaParams.has("qaProgramStatusSpaces")) {
		void import("./qa/programStatusSpaces").then((probe) =>
			probe.runProgramStatusSpacesProbe(),
		);
	}
	if (qaParams.has("qaContentSecurityPolicy")) {
		void import("./qa/contentSecurityPolicy").then((probe) =>
			probe.runContentSecurityPolicyProbe(),
		);
	}
	if (qaParams.has("qaStorageSettings")) {
		void import("./qa/storageSettings").then((probe) =>
			probe.runStorageSettingsProbe(),
		);
	}
	if (qaParams.has("qaLaunchFeatureSettings")) {
		void import("./qa/launchFeatureSettings").then((probe) =>
			probe.runLaunchFeatureSettingsProbe(),
		);
	}
	if (qaParams.has("qaWorkDetailLayout")) {
		void import("./qa/workDetailLayout").then((probe) =>
			probe.runWorkDetailLayoutProbe(),
		);
	}
	if (qaParams.has("qaWorkConversationImages")) {
		void import("./qa/workConversationImages").then((probe) =>
			probe.runWorkConversationImagesProbe(),
		);
	}
	if (qaParams.has("qaWorkFileLinks"))
		void import("./qa/workFileLinks").then((probe) => probe.runWorkFileLinksProbe());
	if (qaParams.has("qaConversationRhythm")) {
		void import("./qa/conversationRhythm").then((probe) =>
			probe.runConversationRhythmProbe(),
		);
	}
	if (qaParams.has("qaAgentStatusMarks")) {
		void import("./qa/agentStatusMarks").then((probe) =>
			probe.runAgentStatusMarksProbe(),
		);
	}
	if (qaParams.has("qaBackendReleaseChip")) {
		void import("./qa/backendReleaseChip").then((probe) =>
			probe.runBackendReleaseChipProbe(),
		);
	}
	if (qaParams.has("qaHeldPromptsWait")) {
		void import("./qa/heldPromptsWait").then((probe) =>
			probe.runHeldPromptsWaitProbe(),
		);
	}
	if (qaParams.has("qaShellLead")) {
		void import("./qa/shellLead").then((probe) => probe.runShellLeadProbe());
	}
	if (qaParams.has("qaAgentLead")) {
		void import("./qa/agentLead").then((probe) => probe.runAgentLeadProbe());
	}
	if (qaParams.has("qaCliRehostWindow")) {
		void import("./qa/cliRehostWindow").then((probe) =>
			probe.runCliRehostWindowProbe(),
		);
	}
	if (qaParams.has("qaRunNameTitles")) {
		void import("./qa/runNameTitles").then((probe) =>
			probe.runRunNameTitlesProbe(),
		);
	}
	if (qaParams.has("qaHeavyAgentSeed")) {
		void import("./qa/heavyAgentSeed").then((probe) =>
			probe.runHeavyAgentSeedProbe(),
		);
	}
	if (qaParams.has("qaWorkLargeWindow")) {
		void import("./qa/workLargeWindow").then((probe) =>
			probe.runWorkLargeWindowProbe(),
		);
	}
	if (qaParams.has("qaWorkViewWindows")) {
		void import("./qa/workViewWindows").then((probe) =>
			probe.runWorkViewWindowsProbe(),
		);
	}
	if (qaParams.has("qaWorkViewLive")) {
		void import("./qa/workViewLive").then((probe) =>
			probe.runWorkViewLiveProbe(),
		);
	}
	if (qaParams.has("qaWorkComposerQueue")) {
		void import("./qa/workComposerQueue").then((probe) =>
			probe.runWorkComposerQueueProbe(),
		);
	}
	if (qaParams.has("qaFeedbackPanes")) {
		void import("./qa/feedbackPanes").then(async (probe) => {
			if (!(await cliServer))
				throw new Error("Feedback QA requires CLI observers");
			await probe.runFeedbackPaneProbe();
		});
	}
	if (qaParams.has("qaPaneAppRestart")) {
		void import("./qa/paneAppRestart").then(async (probe) => {
			if (!(await cliServer) || !(await restartParticipant))
				throw new Error(
					"Pane restart QA requires CLI and restart participants",
				);
			await probe.runPaneAppRestartProbe();
		});
	}
	if (qaParams.has("qaRecoveryAdmission")) {
		void import("./qa/recoveryAdmission").then(async (probe) => {
			if (!(await cliServer))
				throw new Error("Recovery QA requires CLI observers");
			await probe.runRecoveryAdmissionProbe();
		});
	}
	if (qaParams.has("qaManagedSuccessorAdoption")) {
		void import("./qa/managedSuccessorAdoption").then(async (probe) => {
			if (!(await cliServer))
				throw new Error("Successor QA requires CLI observers");
			await probe.runManagedSuccessorAdoptionProbe();
		});
	}
	if (qaParams.has("qaMobileSimulator")) {
		void import("./qa/mobileSimulator").then((probe) =>
			probe.runMobileSimulatorProbe(),
		);
	}
	if (qaParams.has("qaBrowserPanel")) {
		void import("./qa/browserPanel").then((probe) =>
			probe.runBrowserPanelProbe(),
		);
	}
	if (qaParams.has("qaChatDraftWindows")) {
		void import("./qa/chatDraftWindows").then(async (probe) => {
			if (!(await cliServer))
				throw new Error("Chat draft QA requires CLI observers");
			await probe.runChatDraftWindowsProbe();
		});
	}
	if (qaParams.has("qaChatProviderExit")) {
		void import("./qa/chatProviderExit").then((probe) =>
			probe.runChatProviderExitProbe(),
		);
	}
	if (qaParams.has("qaChatTurnFailure")) {
		void import("./qa/chatTurnFailure").then((probe) =>
			probe.runChatTurnFailureProbe(),
		);
	}
	if (qaParams.has("qaChatHeldPrompt")) {
		void import("./qa/chatHeldPrompt").then((probe) =>
			probe.runChatHeldPromptProbe(),
		);
	}
	if (
		qaParams.has("qaChatLargeWindow") &&
		windowRole.kind !== "sessionWindow"
	) {
		void import("./qa/chatLargeWindow").then((probe) =>
			probe.runChatLargeWindowProbe(),
		);
	}
	if (qaParams.has("qaManagedRehostSync")) {
		void import("./qa/managedRehostSync").then(async (probe) => {
			if (!(await cliServer))
				throw new Error("Rehost QA requires CLI observers");
			await probe.runManagedRehostSyncProbe();
		});
	}
	void import("./qa/designModeProbe").then((probe) =>
		probe.maybeRunDesignModeProbe(),
	);
	if (qaParams.has("qaFloatingPaneDrag")) {
		void import("./qa/floatingPaneDragProbe").then((probe) =>
			probe.runFloatingPaneDragProbe(),
		);
	}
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
} else if (import.meta.env.DEV && qaParams.has("qaSlackShare")) {
	import("./qa/slackShare")
		.then(({ SlackShareQaRoot }) => root.render(<SlackShareQaRoot />))
		.catch((error) => renderEntryFailure(error));
} else if (import.meta.env.DEV && qaParams.has("qaSlackConnections")) {
	import("./qa/slackConnections")
		.then(({ SlackConnectionsQaRoot }) =>
			root.render(<SlackConnectionsQaRoot />),
		)
		.catch((error) => renderEntryFailure(error));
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
