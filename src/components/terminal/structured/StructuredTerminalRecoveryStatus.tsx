import { definePaneAction } from "@/lib/workspace/pane/paneAction";
import {
	type ReactNode,
	useCallback,
	useEffect,
	useLayoutEffect,
	useMemo,
	useRef,
	useState,
} from "react";
import { CopyFailureDetailsButton } from "@/components/common/FailureDetails";
import { ContinuationSentence } from "@/components/sessions/ContinuationSentence";
import {
	SessionMessage,
	type SessionMessagePlacement,
	type SessionRecoveryAction,
	SessionRecoveryMessage,
} from "@/components/terminal/structured/SessionRecoveryMessage";
import {
	usePaneRecoveryFailure,
	usePaneRecoveryRunning,
} from "@/components/terminal/usePaneRecoveryRunning";
import { Button } from "@/components/ui/button";
import { Alert } from "@/components/ui/alert";
import { usePaneActionPending } from "@/components/workspace/useNamedPaneAction";
import { usePaneActions } from "@/components/workspace/usePaneActions";
import { REMOTE_HMUX_HOST_ABSENT } from "@/lib/hmux/failure/structuredTerminalAttachFailure";
import { serverSignInNeeded } from "@/lib/agents/serverSignIn";
import { t } from "@/lib/i18n";
import { sessionRecoveryCopy } from "@/lib/terminal/sessionRecoveryCopy";
import type { TerminalFailureMessageId } from "@/lib/terminal/state/terminalFailurePresentation";
import type {
	TerminalAttachRecovery,
	TerminalAttachWorktreeStatus,
} from "@/lib/terminal/terminalAttachRecovery";
import {
	type TerminalRecoveryFailure,
	sessionStartFailureReason,
	terminalRecoveryFailure,
	terminalRecoveryFailureMessageId,
} from "@/lib/terminal/terminalRecoveryFailure";

interface StructuredTerminalRecoveryStatusProps {
	readonly paneId?: string;
	readonly ended?: boolean;
	readonly connectionPending?: boolean;
	readonly error?: string;
	readonly errorMessageId?: TerminalFailureMessageId;
	readonly onDismiss?: () => void;
	readonly attachRecovery?: TerminalAttachRecovery;
	/** The session's typed failure says its provider exited at the sign-in
	 *  screen: starting the same signed-out account again would park on that
	 *  screen, so the message offers the pane's sign-in recovery instead of
	 *  self-healing. */
	readonly signInRequired?: boolean;
	readonly onPresentationChange?: (visible: boolean) => void;
	readonly placement?: SessionMessagePlacement;
	/** What a surface that wakes a resting Agent by writing to it shows in
	 * place of the status, unless something else has to be done first. */
	readonly renderResting?: () => ReactNode;
	/** What the place shows while there is nothing to say. */
	readonly fallback?: ReactNode;
}

/** Owns the user-visible recovery lifecycle without participating in transport. */
export function StructuredTerminalRecoveryStatus({
	paneId,
	ended = false,
	connectionPending = false,
	error,
	errorMessageId,
	onDismiss,
	attachRecovery,
	signInRequired = false,
	onPresentationChange,
	placement = "pane",
	renderResting,
	fallback = null,
}: StructuredTerminalRecoveryStatusProps) {
	const [resumeState, setResumeState] = useState<
		"idle" | "resuming" | "recreating" | "failed"
	>("idle");
	const [worktreeStatus, setWorktreeStatus] = useState<
		TerminalAttachWorktreeStatus | "inspecting" | "none"
	>("none");
	const [actionFailure, setActionFailure] =
		useState<TerminalRecoveryFailure>();
	const [errorDetailsOpen, setErrorDetailsOpen] = useState(false);
	const autoResumeAttemptedRef = useRef(false);
	const heldRefusalRevisionRef = useRef<number | undefined>(undefined);
	const continuationCheckRevision = attachRecovery?.continuationCheckRevision;
	const continuationCheckRevisionRef = useRef(continuationCheckRevision);
	continuationCheckRevisionRef.current = continuationCheckRevision;
	const worktreeRecoveryRef = useRef(attachRecovery?.worktree);
	worktreeRecoveryRef.current = attachRecovery?.worktree;
	const worktreePath = attachRecovery?.worktree?.path;
	const worktreeBranch = attachRecovery?.worktree?.branch;
	const startsFresh = attachRecovery?.intent === "start_fresh";
	const reconnects = attachRecovery?.intent === "reconnect";
	const continuation = attachRecovery?.continuation;
	const checking = attachRecovery?.checkingContinuation === true;
	const rehosting = usePaneActionPending(paneId ?? "", "rehost");
	const replacing = rehosting || attachRecovery?.transitioning === true;
	const recoveryVisible = Boolean(!replacing && error && attachRecovery);
	const restart = error && attachRecovery?.restart;
	const speaks = recoveryVisible || !!restart;
	// Include the ready-to-run render so manual controls cannot flash before
	// the automatic effect starts. Inspection alone keeps its manual escape.
	const automaticResumeReady = Boolean(
		attachRecovery?.automatic &&
			!attachRecovery.unresumable &&
			!signInRequired &&
			!continuation &&
			!checking &&
			!attachRecovery.heldElsewhere &&
			resumeState === "idle" &&
			(worktreePath === undefined ||
				worktreeStatus === "present" ||
				worktreeStatus === "occupied" ||
				worktreeStatus === "unavailable"),
	);
	// The app brings the session back by itself, or a person asked for it here.
	const broughtBack = usePaneRecoveryRunning(paneId);
	const paneRecoveryFailure = usePaneRecoveryFailure(paneId);
	const card = placement === "card";
	const attempting = resumeState === "resuming" || resumeState === "recreating";
	const recovering =
		automaticResumeReady || broughtBack || attempting || (card && replacing);
	useLayoutEffect(() => {
		onPresentationChange?.(speaks);
		return () => {
			if (speaks) onPresentationChange?.(false);
		};
	}, [onPresentationChange, speaks]);
	useEffect(() => {
		if (!error || !worktreePath) {
			setWorktreeStatus("none");
			return;
		}
		let current = true;
		setWorktreeStatus("inspecting");
		void worktreeRecoveryRef.current
			?.inspect()
			.then((status) => {
				if (current) setWorktreeStatus(status);
			})
			.catch(() => {
				// Inspection only selects presentation. It never rejects Resume.
				if (current) setWorktreeStatus("unavailable");
			});
		return () => {
			current = false;
		};
	}, [error, worktreePath, worktreeBranch]);
	const resumeAction = useCallback(async () => {
		if (!attachRecovery) throw new Error("recovery unavailable");
		setResumeState("resuming");
		setActionFailure(undefined);
		// The owning transport or runtime clears this presentation after success.
		// A refused action keeps its details. It remains available while a retry
		// can work: not once another live session holds the conversation.
		try {
			return await attachRecovery.resume();
		} catch (cause) {
			const failure = terminalRecoveryFailure("resume", cause);
			heldRefusalRevisionRef.current = failure.heldElsewhere
				? continuationCheckRevisionRef.current
				: undefined;
			setResumeState("failed");
			setActionFailure(failure);
			throw cause;
		}
	}, [attachRecovery]);
	const reconnectAction = useMemo(
		() => definePaneAction({
			description: "Reconnect this pane to the same session without restarting its provider or replaying input.",
			parameters: {},
		}, async () => ({ outcome: "pending", value: await resumeAction() })),
		[resumeAction],
	);
	const recoveryAction = reconnects ? reconnectAction : resumeAction;
	const recreateWorktreeAction = useCallback(async () => {
		const worktree = attachRecovery?.worktree;
		if (!attachRecovery || !worktree) {
			throw new Error("worktree recovery unavailable");
		}
		setResumeState("recreating");
		setActionFailure(undefined);
		try {
			await worktree.recreate();
		} catch (cause) {
			setResumeState("failed");
			setActionFailure(terminalRecoveryFailure("recreate", cause));
			throw cause;
		}
		try {
			await attachRecovery.resume();
		} catch (cause) {
			// Restoration succeeded even if the independent Host launch did not.
			setWorktreeStatus("present");
			setResumeState("failed");
			setActionFailure(terminalRecoveryFailure("resume", cause));
			throw cause;
		}
	}, [attachRecovery]);

	const worktreeMissing = worktreeStatus === "missing" && !continuation;
	const signInVisible = signInRequired && !worktreeMissing && !continuation;
	const signInRecovery = signInVisible ? attachRecovery?.signIn : undefined;
	const signInAction = signInRecovery?.signIn;
	const switchAccountAction = signInRecovery?.switchAccount;
	const heldElsewhere =
		attachRecovery?.heldElsewhere === true ||
		(resumeState === "failed" && actionFailure?.heldElsewhere === true);
	const openHeldSession = attachRecovery?.openHeldSession;
	const unresumable = attachRecovery?.unresumable === true;
	const close = attachRecovery?.close;
	// Each button's exact handler doubles as the pane's named action so UI and
	// `dure client pane act` stay one authority with honest action semantics.
	// Only what can work now is offered: no session is resumed while another
	// one holds its conversation, before that is known, or when it cannot be
	// resumed.
	const actions: readonly SessionRecoveryAction[] = checking || continuation
		? []
		: heldElsewhere
			? [
					...(openHeldSession
						? [
								{
									name: "open_in_sessions",
									label: t("terminal.recovery.openInSessions"),
									run: async () => openHeldSession(),
								},
							]
						: []),
					...(close
						? [{ name: "close", label: t("common.close"), run: async () => close() }]
						: []),
				]
			: unresumable
				? close
					? [{ name: "close", label: t("common.close"), run: async () => close() }]
					: []
			: [
				...(worktreeMissing
					? [
							{
								name: "recreate_worktree",
								label: t("terminal.recovery.recreateWorktree"),
								run: recreateWorktreeAction,
							},
						]
					: []),
				...(signInAction
					? [
							{
								name: "sign_in",
								label: t("agents.chat.recovery.signIn"),
								run: async () => signInAction(),
							},
						]
					: []),
				...(switchAccountAction
					? [
							{
								name: "switch_account",
								label: t("agents.chat.recovery.chooseAccount"),
								run: async () => switchAccountAction(),
							},
						]
					: []),
				{
					name: attachRecovery?.intent ?? "resume",
					label: t(
						startsFresh
							? "agents.conversation.startFresh"
							: worktreeMissing
								? "terminal.recovery.resumeWithoutWorktree"
								: reconnects
									? "terminal.recovery.reconnect"
									: "terminal.recovery.resume",
					),
					run: recoveryAction,
				},
			];
	usePaneActions(
		JSON.stringify([attachRecovery?.ownerKey, attachRecovery?.intent, worktreePath, worktreeBranch]),
		paneId ? {
			paneId,
			status: error ? "attach_failed" : ended ? "ended" : connectionPending ? "connecting" : "attached",
			...(error ? { error } : {}),
			...(attachRecovery?.context ? { context: attachRecovery.context } : {}),
			actions:
				recoveryVisible && !recovering
					? {
							...Object.fromEntries(actions.map(({ name, run }) => [name, run])),
							// The sentence's own name is this action's control.
							...(continuation
								? { show_agent: async () => continuation.show() }
								: {}),
						}
					: {},
		} : undefined,
	);

	// Self-healing resumes once per failure episode. A cleared error arms the
	// next episode, while a failed attempt leaves the manual action available.
	useEffect(() => {
		if (!error) {
			autoResumeAttemptedRef.current = false;
			setResumeState("idle");
			setActionFailure(undefined);
			return;
		}
		if (replacing || !automaticResumeReady || autoResumeAttemptedRef.current) {
			return;
		}
		autoResumeAttemptedRef.current = true;
		void recoveryAction().catch(() => {});
	}, [error, automaticResumeReady, recoveryAction, replacing]);

	// What is known about who holds the conversation replaces what the last
	// refusal said. When that session ends — or a later ledger check confirms
	// nobody holds the claim — the pane can resume again.
	const answered =
		continuation !== undefined || attachRecovery?.heldElsewhere === true;
	const clearedAfterRefusal =
		resumeState === "failed" &&
		actionFailure?.heldElsewhere === true &&
		!answered &&
		continuationCheckRevision !== undefined &&
		heldRefusalRevisionRef.current !== undefined &&
		continuationCheckRevision > heldRefusalRevisionRef.current;
	useEffect(() => {
		if (!answered && !clearedAfterRefusal) return;
		heldRefusalRevisionRef.current = undefined;
		setResumeState("idle");
		setActionFailure(undefined);
	}, [answered, clearedAfterRefusal]);

	const namesCause =
		attachRecovery?.startSession !== undefined ||
		attachRecovery?.remote === true;
	const failedStartCause = namesCause
		? resumeState === "failed" && actionFailure && !actionFailure.heldElsewhere
			? actionFailure.detail
			: resumeState === "idle"
				? paneRecoveryFailure
				: undefined
		: undefined;
	const errorDetails = [
		attachRecovery?.context,
		attachRecovery?.worktree
			? `worktree=${attachRecovery.worktree.path} branch=${attachRecovery.worktree.branch}`
			: undefined,
		error,
		actionFailure?.detail ??
			(resumeState === "idle" ? paneRecoveryFailure : undefined),
	]
		.filter(Boolean)
		.join("\n");

	if (restart) {
		return (
			<SessionMessage
				placement={placement}
				text={restart.text}
				keepActionInline
				actions={restart.action && (
					<Button
						type="button"
						variant="outline"
						size="xs"
						onClick={restart.finish}
						disabled={restart.busy}
					>
						{restart.action}
					</Button>
				)}
			/>
		);
	}

	// The terminal shows a replacement that something else started. Only a card,
	// which shows no terminal, and the person who asked for it are told.
	if (!error || (replacing && !card && !attempting)) return fallback;
	if (!attachRecovery) {
		const visibleError = errorMessageId ? t(errorMessageId) : error;
		// Only the failure owner can acknowledge an operation notice. A
		// missing recovery handler does not make a connection failure dismissible.
		return (
			<Alert
				surface="dock"
				className="absolute inset-x-2 top-2 z-20"
				dismiss={
					onDismiss ? { label: t("common.close"), onClick: onDismiss } : undefined
				}
				action={<CopyFailureDetailsButton details={errorDetails} />}
			>
				{visibleError}
			</Alert>
		);
	}

	if (recovering) {
		return (
			<SessionMessage
				placement={placement}
				text={t(
					resumeState === "recreating"
						? "terminal.recovery.recreatingWorktree"
						: startsFresh
							? "common.restarting"
							: reconnects
								? "terminal.recovery.reconnecting"
								: "terminal.recovery.resuming",
				)}
			/>
		);
	}

	if (
		renderResting &&
		attachRecovery.restingSinceMs !== undefined &&
		// Until the inspection answers, a worktree counts as there: nearly every
		// one is, and the status would only flash before the box.
		!worktreeMissing &&
		resumeState !== "failed" &&
		!signInRequired &&
		!checking &&
		!continuation &&
		!heldElsewhere &&
		!failedStartCause
	) {
		return renderResting();
	}

	// Only the person's press copies a sign-in, so neither way on is one of the
	// pane's named actions, which other agents can run.
	if (
		attachRecovery.askServerSignIn &&
		failedStartCause &&
		serverSignInNeeded(failedStartCause) &&
		!checking &&
		!continuation &&
		!heldElsewhere
	) {
		return attachRecovery.askServerSignIn({
			placement,
			refusal: failedStartCause,
			start: () => void recoveryAction().catch(() => {}),
		});
	}

	return (
		<SessionRecoveryMessage
			placement={placement}
			actions={actions}
			details={errorDetails}
			detailsOpen={errorDetailsOpen}
			onDetailsOpenChange={setErrorDetailsOpen}
			copy={sessionRecoveryCopy(attachRecovery, {
				worktreeMissing,
				signInRequired: signInVisible,
				endUnconfirmed: error.includes(REMOTE_HMUX_HOST_ABSENT),
			})}
			instead={
				continuation ? (
					<ContinuationSentence
						name={continuation.agentName}
						onShow={continuation.show}
					/>
				) : heldElsewhere ? (
					t("terminal.recovery.heldElsewhere")
				) : failedStartCause ? (
					<>
						<span>
							{t(
								reconnects ||
									actionFailure?.busy ||
									actionFailure?.operation === "recreate"
									? terminalRecoveryFailureMessageId(actionFailure, reconnects)
									: "terminal.recovery.startFailed",
							)}
						</span>
						<span className="mt-0.5 block text-[0.92em] break-words text-muted-foreground/80">
							{sessionStartFailureReason(failedStartCause)}
						</span>
					</>
				) : resumeState === "failed" ? (
					t(terminalRecoveryFailureMessageId(actionFailure, reconnects))
				) : undefined
			}
		/>
	);
}
