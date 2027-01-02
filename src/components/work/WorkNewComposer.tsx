import { pickedRequest, type ProviderPick, useWorkProviderCheck } from "./useWorkProviderCheck";
import { useWorkNewAttachments, type ManualLogin } from "./useWorkNewAttachments";
import { WorkProviderRefusal } from "./WorkProviderRefusal";
import { useWorkProviderRefusal } from "./useWorkProviderRefusal";
import { startOnLogin } from "@/lib/work/providerRefusal";
import {
	AddRemoteProjectDialog,
	AddSshHostDialog,
} from "@/components/ssh/SshHostDialogs";
import { markOnboardingDismissed } from "@/lib/onboarding/onboardingEntry";
import { readNewAgentAttempt } from "@/lib/work/newAgentAttempt";
import { useWorkImportSessionStore } from "@/lib/work/workImportSessionStore";
import { CloudTaskQuestion } from "@/lib/work/startPlace";
import { WorkNewRecovery } from "./WorkNewRecovery";
import { WorkNewGreeting } from "./WorkNewGreeting";
import {
	type ReactNode,
	useCallback,
	useEffect,
	useLayoutEffect,
	useMemo,
	useRef,
	useState,
	useSyncExternalStore,
} from "react";
import { GitBranch, Paperclip } from "lucide-react";
import {
	ChatComposerShell,
	ChatComposerSendButton,
} from "@/components/agents/chat/ChatComposerShell";
import { ChatComposerAttachments } from "@/components/agents/chat/ChatAttachments";
import {
	FileDropArea,
	useAreaFileDrops,
} from "@/components/files/FileDropArea";
import { useDraftAttachmentPictures } from "@/components/files/useDraftAttachmentPictures";
import { ProviderGlyph } from "@/components/agents/ProviderLogo";
import { canLaunchProvider, launchPlatform } from "@/lib/agents/providerCatalog";
import { Alert } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { WorkNewStarting, WorkNewCheckWarning } from "./WorkNewStartStatus";
import { IconButton } from "@/components/ui/icon-button";
import { Input } from "@/components/ui/input";
import { Titled } from "@/components/ui/tooltip";
import { QuickDispatchFolderDialog } from "@/components/agents/quickDispatch/QuickDispatchFolderDialog";
import {
	providerInstallCommand,
	providerInstallGuidanceForRun,
} from "@/lib/agents/providerInstallCommand";
import { t } from "@/lib/i18n";
import {
	draftAt,
	draftPlace,
	useComposerDrafts,
} from "@/lib/team/composerDrafts";
import { conversationKey } from "@/lib/team/teamModel";
import { NEW_AGENT_DRAFT, appendNewAgentDraft, launchIntent, type NewAgentChoices } from "@/lib/work/newAgentDraft";
import { useWorkNewTerminal } from "./useWorkNewTerminal";
import { usesIsolatedWorktree } from "@/lib/work/newAgentCheckout";
import { WorkNewFolderMenu } from "./WorkNewFolderMenu";
import {
	NewAgentNotStarted,
	startNewAgent,
	type StartNewAgent,
	type StartedNewAgent,
} from "@/lib/work/startNewAgent";
import { startFailureDetails } from "@/lib/agents/startStepFailure";
import { useWorkNewQueueAction, type WorkNewQueueProps } from "./WorkNewQueueAction";
import { staleWorkPreview, workNewLaunchErrorText } from "./workNewLaunchError";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { MAX_AGENT_DISPLAY_NAME_LENGTH } from "@/lib/agents/agentDisplayName";
import { useNewAgentName } from "./useNewAgentName";
import { useWorkNew } from "./useWorkNew";
import { useWorkProviderInstall } from "./useWorkProviderInstall";
import { cloudProblem, cloudProvider } from "@/lib/work/cloudPlace";
import { WholeWords } from "@/components/ui/whole-words";
import { WorkNewRunLine } from "./WorkNewRunLine";
import { WorkNewBackendLine } from "./WorkNewBackendLine";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { isTauri } from "@/lib/ipc/core";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { useReadAtBackendStart } from "@/lib/platform/previousBackend";
import {
	recentSessionHistoryScopeKey,
	recentSessionHistorySnapshot,
	subscribeRecentSessionHistory,
} from "@/lib/sessions/recentSessionHistoryResource";
import { inspectLocalProject } from "@/lib/spaces/projectAdd";
import { pickProjectFolder } from "@/lib/spaces/pickProjectFolder";
import { useRowName } from "./useWorkConversations";
import { PROVIDERS } from "@/types";

type WorkNewComposerProps = WorkNewQueueProps & {
	launch?: StartNewAgent;
	onSent?(result: StartedNewAgent): void;
	onCancel?(): void;
	autoFocus?: boolean;
	to?: ReactNode;
};

export function WorkNewComposer(props: WorkNewComposerProps) {
	return (
		<FileDropArea className="@container/chat flex min-h-0 min-w-0 flex-1 flex-col justify-end">
			<NewComposer {...props} />
		</FileDropArea>
	);
}

function NewComposer({ launch = startNewAgent, queue, queueSupported, onSent, onQueued, onCancel, autoFocus = true, to }: WorkNewComposerProps) {
	const state = useWorkNew();
	useLayoutEffect(() => {
		if (!state.choices || !state.open) state.show();
		try {
			const saved = readNewAgentAttempt();
			if (saved && !state.attempt) state.restoreAttempt(saved.request);
		} catch (cause) {
			setError(cause instanceof Error ? cause.message : String(cause));
		}
	}, []);
	const draft = useComposerDrafts((state) => draftAt(state, NEW_AGENT_DRAFT));
	const changeDraft = (patch: Partial<typeof draft>) =>
		useComposerDrafts.getState().change(NEW_AGENT_DRAFT, () => patch);
	const [failed, setCause] = useState<unknown>();
	const [failure, setError] = useState<string>();
	const [failedFor, setFailedFor] = useState<NewAgentChoices & { body?: string }>();
	// Whose installer finished after a start that missed it, until the next send.
	const [installed, setInstalled] = useState<Pick<typeof state.choices, "provider" | "hostId">>();
	const hostName =
		state.hosts.find((host) => host.id === state.choices?.hostId)?.name ?? null;
	// A failed start stands above the box, where its details have room, and so
	// does a missing CLI with its installer.
	const installOffered = failedFor && providerInstallGuidanceForRun(failed, {
		provider: failedFor.provider,
		source: failedFor.hostId ? "ssh" : "local",
	}) !== undefined;
	// A missing CLI says nothing about another provider or machine chosen since.
	const elsewhere = installOffered &&
		(failedFor.provider !== state.choices.provider || failedFor.hostId !== state.choices.hostId);
	const providerCheck = useWorkProviderCheck(state, launch);
	const [menuOpen, setMenuOpen] = useState(false);
	const { refusal, refusedStart, localSetup, unfinished } = useWorkProviderRefusal(
		state, failed, failedFor, setCause, setError,
	);
	const asking = failed instanceof CloudTaskQuestion && !state.attempt && !draft.files.length &&
		failedFor?.body === draft.body && failedFor.provider === state.choices.provider &&
		// What the cloud would see depends on the repository, too.
		failedFor.projectId === state.choices.projectId && failedFor.folderPath === state.choices.folderPath &&
		failedFor.cloud === state.choices.cloud && failedFor.cloudIfPossible === state.choices.cloudIfPossible &&
		state.choices.cloudSetFor === undefined;
	useEffect(() => {
		if (failed instanceof CloudTaskQuestion && !asking) {
			setCause(undefined);
			setFailedFor(undefined);
		}
	}, [failed, asking]);
	const cause = elsewhere || refusal || refusedStart || unfinished ? undefined : failed;
	// A saved start that couldn't be checked because this computer's backend
	// wasn't up is checked again once it is (#4418), which starts nothing.
	const backendStarting = useReadAtBackendStart(
		state.attempt && !state.attempt.hostId ? LOCAL_BACKEND_PROFILE : undefined,
		failure !== undefined && !draft.sending,
		() => {
			if (state.attempt) void sendAttempt(state.attempt, true);
		},
	);
	const error = elsewhere || backendStarting || refusal || refusedStart || unfinished ? undefined : failure;
	const failureDetails = startFailureDetails(cause);
	const [checking, setChecking] = useState(false);
	const checked = useRef<string | undefined>(undefined);
	const shown = state.attempt ?? draft;
	const cloud = state.choices.cloud && cloudProvider(state.choices.provider);
	const starting = draft.sending && !checking && !providerCheck.pick;
	const activeTarget = state.attempt ?? state.choices;
	const activeHostName =
		state.hosts.find((host) => host.id === activeTarget.hostId)?.name ?? null;
	const startingLabel = activeHostName
		? t("agents.quickDispatch.progress.startingOn", { host: activeHostName })
		: t("agents.quickDispatch.progress.starting");
	const runProviderInstall = useWorkProviderInstall(state.activeSpaceId);
	const platform = launchPlatform(Boolean(state.choices.hostId || state.choices.cloud));
	const unsupported = !state.choices.autoProvider && !canLaunchProvider(state.choices.provider, platform);
	const installedProviders = (state.installed ?? []).filter(id => canLaunchProvider(id, platform));
	const installedJustFinished =
		installed?.provider === state.choices.provider &&
		installed.hostId === state.choices.hostId;
	const showMissingLocalProviderBanner =
		!unsupported &&
		Boolean(state.installedDetected) &&
		!state.auto?.enabled && !state.auto?.pending && !state.auto?.missing &&
		!state.choices.hostId &&
		!cloud &&
		!draft.sending &&
		!state.attempt &&
		!installOffered &&
		!installedJustFinished &&
		!installedProviders.includes(state.choices.provider);
	const missingInstallCommand = showMissingLocalProviderBanner
		? providerInstallCommand(state.choices.provider)
		: undefined;
	const installedAlternatives = showMissingLocalProviderBanner
		? installedProviders.filter(
				(provider) =>
					provider !== state.choices.provider &&
					(!state.providers || state.providers.includes(provider)),
			)
		: [];
	const problem = unsupported ? t("work.new.noTurnEndOnWindows") :
		cloudProblem(
			state.choices.provider,
			state.choices.cloud,
			shown.files.length,
			Boolean(state.project || state.choices.folderPath),
			state.choices.accountId,
		);
	const showWorktreeIsolationCue =
		Boolean(state.folder) &&
		usesIsolatedWorktree(state.isRepo, state.checkout, Boolean(cloud));
	const [editingName, setEditingName] = useState(false);
	const [serverOpen, setServerOpen] = useState(false);
	const [folderOpen, setFolderOpen] = useState(false);
	const [pickingFolder, setPickingFolder] = useState(false);
	const pickingFolderRef = useRef(false);
	const mountedRef = useRef(true);
	useEffect(() => {
		mountedRef.current = true;
		return () => {
			mountedRef.current = false;
		};
	}, []);
	const fileInput = useRef<HTMLInputElement>(null);
	const input = useRef<HTMLTextAreaElement>(null);
	useLayoutEffect(() => {
		if (autoFocus) input.current?.focus();
	}, [state.focusRequest, autoFocus]);
	// A setup takes minutes, and also ends for someone who types elsewhere by
	// then, or who only comes back to New: neither loses the keyboard to it.
	const waitedForSetup = useRef(false);
	useLayoutEffect(() => {
		if (state.backendSetup) waitedForSetup.current = true;
		else if (state.setupFinished && waitedForSetup.current) {
			waitedForSetup.current = false;
			const active = document.activeElement;
			if (!active || active === document.body || input.current?.form?.contains(active))
				input.current?.focus();
		}
	}, [state.backendSetup, state.setupFinished]);
	const historyScopeKey = useMemo(
		() => recentSessionHistoryScopeKey(state.hosts),
		[state.hosts],
	);
	const getHistorySnapshot = useCallback(
		() => recentSessionHistorySnapshot(historyScopeKey),
		[historyScopeKey],
	);
	const recentHistory = useSyncExternalStore(
		subscribeRecentSessionHistory,
		getHistorySnapshot,
		getHistorySnapshot,
	);
	const showHistoryShortcut =
		recentHistory.loadState !== "ready" || recentHistory.entries.length > 0;
	const openFolderPicker = async () => {
		if (draft.sending || state.attempt || pickingFolderRef.current)
			return;
		if (state.choices.hostId || typeof isTauri !== "function" || !isTauri()) {
			setFolderOpen(true);
			return;
		}
		pickingFolderRef.current = true;
		setPickingFolder(true);
		try {
			const project = await pickProjectFolder(state.inspectChosenFolder, {
				defaultPath: state.choices.folderPath ?? state.project?.path,
				wanted: () => mountedRef.current,
			});
			if (!mountedRef.current) return;
			if (!project) {
				input.current?.focus();
				return;
			}
			setCause(undefined);
			setError(undefined);
			state.change({
				projectId: null,
				folderPath: project.path,
				folderIsRepo: project.isRepo,
			});
			input.current?.focus();
		} catch (cause) {
			if (!mountedRef.current) return;
			setCause(undefined);
			setError(t("common.folderOpenFailed", { e: String(cause) }));
		} finally {
			pickingFolderRef.current = false;
			if (mountedRef.current) setPickingFolder(false);
		}
	};

	const name = useNewAgentName(
		shown.body,
		state.choices.hostId,
		state.choices.name,
	);
	const leadName = useRowName(state.lead);
	const attachments = useWorkNewAttachments({
		files: draft.files,
		submitTarget: state.attempt?.requestId ?? JSON.stringify(launchIntent(state.choices)),
		refusedBy: failed ?? state.auto?.error,
		retryProfile: state.auto?.retryProfile,
		profile: state.auto?.checkingProfile ? "checking" : state.auto?.older ? "older"
			: state.auto?.enabled ? "ready" : undefined,
		submit: (manual, picked) => void submit(manual, picked),
		onError: (message) => {
			setCause(undefined);
			setError(message);
		},
	});
	const pictureOf = useDraftAttachmentPictures(shown.files);
	// Keep the meter’s warning even on a backend without account previews.
	const blocked = state.offline || (state.limited && !state.choices.accountChoice);
	const terminal = useWorkNewTerminal(state, draft, attachments.pending, openFolderPicker, (message) => {
		setCause(undefined);
		setFailedFor(undefined);
		setError(message);
		setInstalled(undefined);
	});
	const unavailable = Boolean(state.backendSetup) || state.checkingBackend ||
		Boolean(problem) || blocked || state.environments?.loading;
	// A start that has no answer yet can always be asked about again.
	const kindWaiting = !!state.choices.workLevel && !state.auto?.levelPick;
	const cannotStart = unsupported && !state.attempt || (terminal.waiting
		? terminal.disabled
		: state.attempt
			? Boolean(state.backendSetup)
			: (!unfinished && state.auto?.missing && !state.auto.retryProfile) || kindWaiting || Boolean(refusal) || unavailable || (state.auto?.pending && !state.auto.enabled && !state.auto.checkingProfile));
	function reportFailure(cause: unknown, request?: NewAgentChoices, refused = true) {
		setCause(cause);
		setFailedFor(request);
		if (!request || cause instanceof CloudTaskQuestion) {
			setInstalled(undefined);
			setError(undefined);
			return;
		}
		const changed = refused && request.workLevel ? staleWorkPreview(cause, request.workLevel.kind) : undefined;
		if (changed) state.auto.refreshPreview();
		setError(changed ?? workNewLaunchErrorText(cause, hostName));
	}
	const queueAction = useWorkNewQueueAction(state, {
		queue, queueSupported, onQueued, pickingFolderRef, mountedRef, inputRef: input,
		hide: Boolean(unsupported || cloud || terminal.waiting),
		disabled: Boolean((state.choices.workLevel ? state.auto?.pending || !state.auto?.levels || (kindWaiting && !refusal) : state.auto?.missing) || state.auto?.retryProfile || (state.auto?.pending && !state.auto.enabled) || problem || attachments.pending || folderOpen || pickingFolder),
		hasDraftContent: Boolean(shown.body.trim() || shown.files.length),
		sending: draft.sending,
		onFailure: reportFailure,
	});
	const composerLocked = attachments.waitingForProfile || draft.sending || queueAction.queueing || Boolean(state.attempt);
	useAreaFileDrops((files) => {
		if (composerLocked || queueAction.isQueueing() || cloud) return;
		input.current?.focus();
		attachments.take(files);
	});
	const submit = async (manual?: ManualLogin, picked?: ProviderPick, answer?: "here" | "cloud") => {
		const current = draftAt(useComposerDrafts.getState(), NEW_AGENT_DRAFT);
		if (
			(picked ? state.attempt || unavailable : manual ? !refusal || state.attempt || unavailable : cannotStart) ||
			(answer && (!asking || current !== draft)) ||
			current.sending ||
			queueAction.isQueueing() ||
			folderOpen ||
			pickingFolderRef.current ||
			(!shown.body.trim() && !shown.files.length)
		)
			return;
		if (terminal.waiting) return terminal.start();
		if (!state.attempt && !picked && attachments.deferSubmit(manual)) return;
		let attempt = state.attempt ?? {
			...(manual ? startOnLogin(state.choices, manual) : state.choices),
			...(answer === "here" ? { cloud: undefined, cloudIfPossible: undefined, placeChosen: true as const } : {}),
			// What the menu doesn't offer here isn't sent either.
			...(state.isRepo ? {} : { checkouts: undefined }),
			// `made_by_new` (agent_start.rs) knows a person's start by this form.
			requestId: crypto.randomUUID(),
			body: current.body,
			files: current.files,
		};
		if (picked) {
			attempt = pickedRequest(attempt, picked, state.selectedAccount);
			state.restoreAttempt(attempt, true);
		} else state.setAttempt(attempt);
		checked.current = attempt.requestId;
		await sendAttempt(
			attempt,
			Boolean(state.attempt && blocked),
			answer === "cloud",
		);
	};
	const sendAttempt = async (
		attempt: NonNullable<typeof state.attempt>,
		checkOnly: boolean,
		sendAnyway = false,
	) => {
		changeDraft({ sending: true });
		setChecking(checkOnly);
		setError(undefined);
		setCause(undefined);
		setInstalled(undefined);
		try {
			const result = sendAnyway ? await launch(attempt, undefined, "sendAnyway") : await providerCheck.send(
				checkOnly ? { ...attempt, checkOnly: true } : attempt,
				(manual) => { attempt = manual; checked.current = manual.requestId; },
			);
			state.setStarted(result);
			if (attempt.workLevel) state.change({ autoProvider: true, workLevel: undefined, workLevelRoute: undefined, effort: null });
			markOnboardingDismissed();
			changeDraft({ body: "", files: [], sending: false });
			state.setAttempt(null);
			state.close();
			if (onSent) onSent(result);
			else
				useWorkConversationStore
					.getState()
					.select(`${result.profile}\n${result.agentId}`);
		} catch (cause) {
			if (cause instanceof NewAgentNotStarted) {
				state.setAttempt(null);
				if (cause.draft)
					changeDraft({ body: cause.draft.body, files: cause.draft.files });
			}
			const unwrapped =
				cause instanceof NewAgentNotStarted ? cause.cause : cause;
			reportFailure(unwrapped, attempt, cause instanceof NewAgentNotStarted);
			changeDraft({ sending: false });
		} finally {
			setChecking(false);
		}
	};
	useEffect(() => {
		const attempt = state.attempt;
		if (!attempt || draft.sending || checked.current === attempt.requestId)
			return;
		checked.current = attempt.requestId;
		void sendAttempt(attempt, true);
	}, [state.attempt?.requestId]);
	const moveToLead = async () => {
		const lead = state.lead;
		if (!lead || composerLocked || queueAction.isQueueing()) return;
		const profile = lead.direct?.source.profile ?? lead.agent?.profile;
		if (!profile) return;
		changeDraft({ sending: true });
		try {
			const opened =
				lead.direct ??
				(lead.agent &&
					(await directConversations().openWith(profile, lead.agent.id)));
			if (!opened || "refused" in opened)
				throw new Error(t("work.conversation.reading"));
			const workspace = directConversations().workspaceOf(profile);
			if (!workspace) throw new Error(t("work.conversation.reading"));
			const place = draftPlace(
				conversationKey(workspace.organization, opened.conversation),
			);
			const drafts = useComposerDrafts.getState();
			if (draftAt(drafts, place).sending) throw new Error(t("common.loading"));
			drafts.change(place, (target) => appendNewAgentDraft(target, draft));
			changeDraft({ body: "", files: [], sending: false });
			state.close();
			useWorkConversationStore.getState().select(lead.key);
		} catch (cause) {
			setCause(undefined);
			setError(cause instanceof Error ? cause.message : String(cause));
			changeDraft({ sending: false });
		}
	};
	return (
		<>
			{!shown.body.trim() && shown.files.length === 0 && !state.attempt && <WorkNewGreeting />}
			<ChatComposerShell
				holdSubmit={attachments.holdSubmit}
				onSubmit={() => void submit()}
				notices={
					<>
						{(cloud || problem) && (
							<p className="mb-2 px-1 text-meta text-muted-foreground">
								{problem ?? (cloud ? cloud.review() : undefined)}
							</p>
						)}
						{!cloud && state.conversations.rows.length === 0 && (
							<div className="mb-2 flex flex-wrap gap-3 px-1 text-meta text-muted-foreground">
								{(state.project || state.choices.folderPath) && (
									<button
										type="button"
										disabled={composerLocked}
										onClick={() =>
											changeDraft({
												body: [draft.body, t("work.new.explain")]
													.filter(Boolean)
													.join("\n\n"),
											})
										}
									>
										{t("work.new.explain")}
									</button>
								)}
								<button
									type="button"
									disabled={composerLocked || pickingFolder}
									onClick={() => void openFolderPicker()}
								>
									{t("work.new.chooseFolder")}
								</button>
								<button
									type="button"
									disabled={composerLocked}
									onClick={() => setServerOpen(true)}
								>
									{t("work.new.useServer")}
								</button>
								{showHistoryShortcut && (
									<button
										type="button"
										onClick={() =>
											useWorkImportSessionStore.getState().openDialog()
										}
									>
										{t("work.new.history")}
									</button>
								)}
							</div>
						)}
						{state.backendSetup && (
							<WorkNewBackendLine
								key={state.backendSetup.host.id}
								{...state.backendSetup}
								disabled={terminal.disabled}
								onStart={terminal.start}
							/>
						)}
						{showMissingLocalProviderBanner && (
							<Alert
								surface="outline"
								tone="neutral"
								role="status"
								data-slot="work-new-missing-provider"
								className="mb-2"
							>
								<div className="flex flex-wrap items-center justify-between gap-2">
									<span className="min-w-0 text-muted-foreground">
										<WholeWords
											text={t("work.new.providerNotInstalled", {
												provider: PROVIDERS[state.choices.provider].label,
											})}
										/>
									</span>
									{(missingInstallCommand || installedAlternatives.length > 0) && (
										<div className="flex flex-wrap items-center gap-1.5">
											{missingInstallCommand && (
												<Button
													type="button"
													size="xs"
													variant="outline"
													className="gap-1.5"
													onClick={() => {
														const target = {
															provider: state.choices.provider,
															hostId: state.choices.hostId,
														};
														runProviderInstall(
															{
																provider: target.provider,
																command: missingInstallCommand,
															},
															{
																onComplete: () => {
																	setCause(undefined);
																	setError(undefined);
																	setInstalled(target);
																	input.current?.focus();
																},
															},
														);
													}}
												>
													<ProviderGlyph
														provider={state.choices.provider}
														className="size-3.5"
													/>
													{t("agents.install.action", {
														provider: PROVIDERS[state.choices.provider].label,
													})}
												</Button>
											)}
											{installedAlternatives.map((alt) => (
												<Button
													key={alt}
													type="button"
													size="xs"
													variant="ghost"
													onClick={() =>
														state.change({
															provider: alt,
															accountId: null,
															model: null,
															effort: null,
															permission: "inherit",
														})
													}
												>
													{t("work.new.useProvider", {
														provider: PROVIDERS[alt].label,
													})}
												</Button>
											))}
										</div>
									)}
								</div>
							</Alert>
						)}
						{state.folderWaits && (
							<p role="status" className="m-0 mb-2 px-1 text-meta text-muted-foreground">
								<WholeWords text={t("work.new.folderWaits")} />
							</p>
						)}
						{attachments.older && (
							<p role="status" className="m-0 mb-2 px-1 text-meta text-status-warn">
								<WholeWords text={hostName ? t("work.new.autoOlder", { host: hostName }) : t("work.new.autoOlderLocal")} />
							</p>
						)}
						{(unfinished || attachments.timedOut) && <WorkNewCheckWarning disabled={cannotStart || composerLocked}
							retry={() => void submit()} settings={() => setMenuOpen(true)} />}
						{refusal && (
							<WorkProviderRefusal refusal={refusal} byKind={!!state.choices.workLevel}
								localSetup={draft.sending ? undefined : localSetup}
								disabled={!!unavailable || draft.sending || (!shown.body.trim() && !shown.files.length)}
								start={(pick) => void submit(pick)} />
						)}
						<WorkNewRecovery
							terminal={terminal}
							state={state}
							cause={cause}
							onAnswer={asking ? (answer) => void submit(undefined, undefined, answer) : undefined}
							disabled={Boolean(cannotStart || composerLocked || attachments.pending)}
							onStartOn={(startOn) => {
								const current = draftAt(useComposerDrafts.getState(), NEW_AGENT_DRAFT);
								if (state.attempt && !current.sending) void sendAttempt({ ...state.attempt, startOn }, false);
							}}
							failure={failureDetails && error ? { text: error, details: failureDetails } : undefined}
							onInstalled={() => {
								setCause(undefined);
								setError(undefined);
								setInstalled(state.choices);
								input.current?.focus();
							}}
						/>
						{state.lead && (
							<p className="mb-2 px-1 text-meta text-muted-foreground">
								{t("work.new.hasLead", { project: state.project?.name ?? "" })}{" "}
								<button
									type="button"
									className="font-medium text-foreground"
									disabled={composerLocked}
									onClick={() => void moveToLead()}
								>
									{t("work.new.writeToLead", { name: leadName })}
								</button>
							</p>
						)}
					</>
				}
				to={
					<div className="flex flex-wrap items-center gap-2 px-1 pb-2 text-xs">
						{to ?? (
							<>
								<span className="text-muted-foreground">
									{t("work.new.to")}
								</span>
								<span className="font-medium">{t("work.new.agent")}</span>
							</>
						)}
						<WorkNewFolderMenu state={state} disabled={composerLocked} onFolder={openFolderPicker} />
						{showWorktreeIsolationCue && (
							<Titled
								title={t("work.new.isolatedWorktreeHint")}
								side="top"
								size="sm"
							>
								<Badge
									variant="secondary"
									size="sm"
									data-slot="work-new-worktree-cue"
									className="font-normal text-muted-foreground"
								>
									<GitBranch aria-hidden="true" />
									{t("work.new.isolatedWorktreeCue")}
								</Badge>
							</Titled>
						)}
						{editingName ? (
							<Input
								autoFocus
								className="h-6 w-96 max-w-full text-xs"
								maxLength={MAX_AGENT_DISPLAY_NAME_LENGTH}
								aria-label={t("work.new.name")}
								value={state.choices.name ?? name}
								onChange={(event) => state.change({ name: event.target.value })}
								onBlur={() => setEditingName(false)}
								onKeyDown={(event) => {
									if (event.key === "Enter" || event.key === "Escape") {
										event.preventDefault();
										event.stopPropagation();
										setEditingName(false);
										input.current?.focus();
									}
								}}
							/>
						) : (
							<button
								type="button"
								className="text-meta text-muted-foreground"
								disabled={composerLocked}
								onClick={() => setEditingName(true)}
							>
								{state.choices.name?.trim()
									? t("work.new.named", { name: state.choices.name })
									: t(shown.body.trim() ? "work.new.namedAfterTask" : "work.new.name")}
							</button>
						)}
					</div>
				}
				header={
					<ChatComposerAttachments
						attachments={shown.files}
						pictureOf={pictureOf}
						onRemove={composerLocked ? undefined : attachments.remove}
					/>
				}
				input={{
					ref: input,
					autoFocus,
					value: shown.body,
					readOnly: composerLocked,
					placeholder: t("work.new.placeholder"),
					onValueChange: (body) => {
						if (!queueAction.isQueueing()) changeDraft({ body });
					},
					...(!cloud && !composerLocked ? attachments.inputProps : {}),
					onKeyDown: (event) => {
						if (event.key === "Escape") {
							event.preventDefault();
							if (asking) return;
							if (attachments.waitingForProfile) attachments.cancelProfile();
							else onCancel?.();
						}
					},
				}}
				controls={
					<>
						{!cloud && (
							<IconButton
								title={t("team.composer.attach")}
								disabled={composerLocked}
								onClick={() => fileInput.current?.click()}
							>
								<Paperclip aria-hidden="true" />
							</IconButton>
						)}
						<input
							hidden
							multiple
							type="file"
							ref={fileInput}
							onChange={(event) => {
								if (composerLocked || queueAction.isQueueing()) return;
								attachments.take([...(event.currentTarget.files ?? [])]);
								event.currentTarget.value = "";
							}}
						/>
					</>
				}
				launch={
					<WorkNewRunLine
						workRefusal={refusal}
						refused={Boolean(refusal || unfinished || attachments.timedOut)}
						pickDuringCheck={attachments.waitingForProfile
							? (provider, accountId) => attachments.pickProvider({ provider, accountId }) : providerCheck.pick}
						menu={{ open: menuOpen, change: setMenuOpen }}
						state={state}
						checking={checking}
						disabled={composerLocked}
						error={
							state.limited
								? t("work.new.limit")
								: state.offline
									? t("work.new.offline", {
											host:
												state.hosts.find(
													(host) => host.id === state.choices.hostId,
												)?.name ?? "",
										})
									: failureDetails || installOffered
										? undefined
										: error
						}
					/>
				}
				below={
					starting && !state.folderWaits ? (
						<WorkNewStarting startingLabel={startingLabel} firstLocalChatNoticeKey={state.firstLocalChatNoticeKey} />
					) : (
						installedJustFinished && (
							<p
								role="status"
								className="m-0 mt-2 px-1 text-meta text-muted-foreground"
							>
								<WholeWords
									text={t("work.new.installerFinished", {
										provider: PROVIDERS[installed.provider].label,
									})}
								/>
							</p>
						)
					)
				}
				besideAction={queueAction.button}
				action={
					<ChatComposerSendButton
						busy={draft.sending || attachments.waitingForProfile}
						label={
							checking
								? t("common.checking")
								: starting
									? startingLabel
									: !draft.sending && state.attempt
										? t("common.retry")
										: undefined
						}
						disabled={cannotStart || attachments.waitingForProfile || draft.sending || queueAction.queueing}
						empty={!shown.body.trim() && !shown.files.length}
					/>
				}
			/>
			{serverOpen && <AddSshHostDialog onClose={() => setServerOpen(false)} />}
			{folderOpen && state.choices.hostId && (
				<AddRemoteProjectDialog
					hostId={state.choices.hostId}
					onClose={() => setFolderOpen(false)}
					onChoosePath={(folderPath, folderIsRepo) =>
						state.change({ projectId: null, folderPath, folderIsRepo })
					}
				/>
			)}
			{folderOpen && !state.choices.hostId && (
				<QuickDispatchFolderDialog
					ensureProjectForPath={inspectLocalProject}
					onReturnFocus={() => input.current?.focus()}
					onClose={() => setFolderOpen(false)}
					onSelected={(project) => {
						state.change({
							projectId: null,
							folderPath: project.path,
							folderIsRepo: project.isRepo,
						});
						setFolderOpen(false);
					}}
				/>
			)}
		</>
	);
}
