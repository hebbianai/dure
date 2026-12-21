import { prepareQaAutorun } from "@/lib/qa/qaAutorunSetup";
import type { ParsedQaFlag } from "@/lib/qa/qaFlag";

type QaLogger = (...args: unknown[]) => void;

export interface QaUrlDispatchContext {
	windowRoleKind: string;
	cliServer: Promise<unknown>;
	restartParticipant: Promise<unknown>;
}

interface QaUrlProbeEntry {
	readonly param: string;
	readonly when?: (context: QaUrlDispatchContext) => boolean;
	readonly run: (context: QaUrlDispatchContext) => Promise<void>;
}

async function requireCliServer(
	context: QaUrlDispatchContext,
	label: string,
): Promise<void> {
	if (!(await context.cliServer)) {
		throw new Error(`${label} requires CLI observers`);
	}
}

/** Unified registry for URL-triggered background QA probes loaded from main.tsx. */
export const QA_URL_PROBES: readonly QaUrlProbeEntry[] = [
	{
		param: "qaWorkViewFolds",
		run: () => import("./workViewFolds").then((p) => p.runWorkViewFoldsProbe()),
	},
	{
		param: "qaWorkViewPicks",
		run: () => import("./workViewPicks").then((p) => p.runWorkViewPicksProbe()),
	},
	{
		param: "qaProgramStatusSpaces",
		run: () =>
			import("./programStatusSpaces").then((p) =>
				p.runProgramStatusSpacesProbe(),
			),
	},
	{
		param: "qaContentSecurityPolicy",
		run: () =>
			import("./contentSecurityPolicy").then((p) =>
				p.runContentSecurityPolicyProbe(),
			),
	},
	{
		param: "qaStorageSettings",
		run: () =>
			import("./storageSettings").then((p) => p.runStorageSettingsProbe()),
	},
	{
		param: "qaLaunchFeatureSettings",
		run: () =>
			import("./launchFeatureSettings").then((p) =>
				p.runLaunchFeatureSettingsProbe(),
			),
	},
	{
		param: "qaWorkDetailLayout",
		run: () =>
			import("./workDetailLayout").then((p) => p.runWorkDetailLayoutProbe()),
	},
	{
		param: "qaWorkConversationImages",
		run: () =>
			import("./workConversationImages").then((p) =>
				p.runWorkConversationImagesProbe(),
			),
	},
	{
		param: "qaWorkFileLinks",
		run: () => import("./workFileLinks").then((p) => p.runWorkFileLinksProbe()),
	},
	{
		param: "qaConversationRhythm",
		run: () =>
			import("./conversationRhythm").then((p) =>
				p.runConversationRhythmProbe(),
			),
	},
	{
		param: "qaAgentStatusMarks",
		run: () =>
			import("./agentStatusMarks").then((p) => p.runAgentStatusMarksProbe()),
	},
	{
		param: "qaBackendReleaseChip",
		run: () =>
			import("./backendReleaseChip").then((p) =>
				p.runBackendReleaseChipProbe(),
			),
	},
	{
		param: "qaHeldPromptsWait",
		run: () =>
			import("./heldPromptsWait").then((p) => p.runHeldPromptsWaitProbe()),
	},
	{
		param: "qaShellLead",
		run: () => import("./shellLead").then((p) => p.runShellLeadProbe()),
	},
	{
		param: "qaAgentLead",
		run: () => import("./agentLead").then((p) => p.runAgentLeadProbe()),
	},
	{
		param: "qaCliRehostWindow",
		run: () =>
			import("./cliRehostWindow").then((p) => p.runCliRehostWindowProbe()),
	},
	{
		param: "qaRunNameTitles",
		run: () => import("./runNameTitles").then((p) => p.runRunNameTitlesProbe()),
	},
	{
		param: "qaHeavyAgentSeed",
		run: () =>
			import("./heavyAgentSeed").then((p) => p.runHeavyAgentSeedProbe()),
	},
	{
		param: "qaWorkLargeWindow",
		run: () =>
			import("./workLargeWindow").then((p) => p.runWorkLargeWindowProbe()),
	},
	{
		param: "qaWorkViewWindows",
		run: () =>
			import("./workViewWindows").then((p) => p.runWorkViewWindowsProbe()),
	},
	{
		param: "qaWorkViewLive",
		run: () => import("./workViewLive").then((p) => p.runWorkViewLiveProbe()),
	},
	{
		param: "qaWorkComposerQueue",
		run: () =>
			import("./workComposerQueue").then((p) => p.runWorkComposerQueueProbe()),
	},
	{
		param: "qaFeedbackPanes",
		run: async (context) => {
			const probe = await import("./feedbackPanes");
			await requireCliServer(context, "Feedback QA");
			await probe.runFeedbackPaneProbe();
		},
	},
	{
		param: "qaPaneAppRestart",
		run: async (context) => {
			const probe = await import("./paneAppRestart");
			if (!(await context.cliServer) || !(await context.restartParticipant)) {
				throw new Error("Pane restart QA requires CLI and restart participants");
			}
			await probe.runPaneAppRestartProbe();
		},
	},
	{
		param: "qaRecoveryAdmission",
		run: async (context) => {
			const probe = await import("./recoveryAdmission");
			await requireCliServer(context, "Recovery QA");
			await probe.runRecoveryAdmissionProbe();
		},
	},
	{
		param: "qaManagedSuccessorAdoption",
		run: async (context) => {
			const probe = await import("./managedSuccessorAdoption");
			await requireCliServer(context, "Successor QA");
			await probe.runManagedSuccessorAdoptionProbe();
		},
	},
	{
		param: "qaMobileSimulator",
		run: () =>
			import("./mobileSimulator").then((p) => p.runMobileSimulatorProbe()),
	},
	{
		param: "qaBrowserPanel",
		run: () => import("./browserPanel").then((p) => p.runBrowserPanelProbe()),
	},
	{
		param: "qaChatDraftWindows",
		run: async (context) => {
			const probe = await import("./chatDraftWindows");
			await requireCliServer(context, "Chat draft QA");
			await probe.runChatDraftWindowsProbe();
		},
	},
	{
		param: "qaChatProviderExit",
		run: () =>
			import("./chatProviderExit").then((p) => p.runChatProviderExitProbe()),
	},
	{
		param: "qaChatTurnFailure",
		run: () =>
			import("./chatTurnFailure").then((p) => p.runChatTurnFailureProbe()),
	},
	{
		param: "qaChatHeldPrompt",
		run: () =>
			import("./chatHeldPrompt").then((p) => p.runChatHeldPromptProbe()),
	},
	{
		param: "qaChatLargeWindow",
		when: (context) => context.windowRoleKind !== "sessionWindow",
		run: () =>
			import("./chatLargeWindow").then((p) => p.runChatLargeWindowProbe()),
	},
	{
		param: "qaManagedRehostSync",
		run: async (context) => {
			const probe = await import("./managedRehostSync");
			await requireCliServer(context, "Rehost QA");
			await probe.runManagedRehostSyncProbe();
		},
	},
	{
		param: "qaFloatingPaneDrag",
		run: () =>
			import("./floatingPaneDragProbe").then((p) =>
				p.runFloatingPaneDragProbe(),
			),
	},
];

interface QaFlagProbeEntry {
	readonly id: string;
	readonly match: (flag: ParsedQaFlag) => boolean;
	readonly run: (flag: ParsedQaFlag) => Promise<void>;
}

/** Unified registry for `/__qa_flag` token and directive probes. */
export const QA_FLAG_PROBES: readonly QaFlagProbeEntry[] = [
	{
		id: "diffpane",
		match: (flag) => flag.tokens.has("diffpane"),
		run: () => import("./diffPaneProbe").then((p) => p.runDiffPaneProbe()),
	},
	{
		id: "deskswitch",
		match: (flag) => flag.tokens.has("deskswitch"),
		run: () => import("./deskSwitchProbe").then((p) => p.runDeskSwitchProbe()),
	},
	{
		id: "designmode",
		match: (flag) =>
			flag.tokens.has("designmode") || flag.directives.has("designmode"),
		run: (flag) =>
			import("./designModeProbe").then((p) => p.runDesignModeProbe(flag)),
	},
];

/** Dispatch all matching URL-param background QA probes. */
export function dispatchQaUrlProbes(
	params: URLSearchParams,
	context: QaUrlDispatchContext,
): Promise<void>[] {
	const launched: Promise<void>[] = [];
	for (const entry of QA_URL_PROBES) {
		if (!params.has(entry.param)) continue;
		if (entry.when && !entry.when(context)) continue;
		launched.push(entry.run(context));
	}
	return launched;
}

/** Dispatch flag-driven QA setup and probes from a single parsed `/__qa_flag`. */
export async function dispatchQaFlagProbes(
	flag: ParsedQaFlag,
	log: QaLogger,
): Promise<"ready" | "reloading"> {
	if (!flag.raw) return "ready";
	if ((await prepareQaAutorun(flag, log)) === "reloading") return "reloading";
	const launched: Promise<void>[] = [];
	for (const entry of QA_FLAG_PROBES) {
		if (entry.match(flag)) {
			launched.push(entry.run(flag));
		}
	}
	await Promise.all(launched);
	return "ready";
}
