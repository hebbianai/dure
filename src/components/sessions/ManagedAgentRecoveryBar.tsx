import { Play, RefreshCw, SquareTerminal, X } from "lucide-react";
import { type ReactNode, useEffect, useState } from "react";
import { useManagedAgentRecoveryBarState } from "@/components/sessions/useManagedAgentRecoveryBarState";
import { DockedSessionMessage } from "@/components/terminal/SessionRegion";
import {
	SessionMessage,
	type SessionMessagePlacement,
} from "@/components/terminal/structured/SessionRecoveryMessage";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/icon-button";
import { SelectField, SelectOption } from "@/components/ui/select-field";
import { usePaneActionPending } from "@/components/workspace/useNamedPaneAction";
import { conversationHistoryCredentialProfile } from "@/lib/agents/agentConversationHistory";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import {
	isConversationHeldElsewhere,
	ManagedCreateRejectedError,
} from "@/lib/hmux/managed/managedCreateResolution";
import { t } from "@/lib/i18n";
import { type Conversation, listConversations } from "@/lib/ipc";
import { startFreshManagedAgentPane } from "@/lib/sessions/managed/managedAgentFreshStart";
import {
	managedAgentRecoveryEntry,
	managedAgentRecoveryHasDeadInput,
} from "@/lib/sessions/managed/managedAgentRecoveryEntry";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { recoverExitedManagedConversationPane } from "@/lib/sessions/managed/managedConversationLaunch";
import { useManagedCredentialSwitchTransition } from "@/lib/sessions/managed/managedCredentialSwitchTransition";
import {
	openLiveConversationWriter,
} from "@/lib/sessions/recovery/openLiveConversationWriter";
import {
	type HmuxManagedPaneBindingV1,
	hmuxPaneConversationId,
} from "@/lib/terminal/terminalBinding";
import { showToast } from "@/lib/toast";
import { invokePaneAction } from "@/lib/workspace/pane/paneActionRegistry";

interface RecoveryFailure {
	message: string;
	heldElsewhere?: boolean;
}

function recoveryFailure(error: unknown): RecoveryFailure {
	if (isConversationHeldElsewhere(error)) {
		return {
			message: t("terminal.recovery.heldElsewhere"),
			heldElsewhere: true,
		};
	}
	return { message: error instanceof Error ? error.message : String(error) };
}

export function ManagedAgentRecoveryBar({
	agentId,
	panelId,
	binding,
	inspectConfirmedExit = true,
	inspectUnknownExit = true,
	disabled = false,
	onOpenShell,
	onTransitioningChange,
	onAvailabilityChange,
	forceConversationSelection = false,
	onDismissSelection,
	placement = "pane",
	suspended = false,
	fallback = null,
}: {
	agentId: string;
	panelId: string;
	binding?: HmuxManagedPaneBindingV1;
	inspectConfirmedExit?: boolean;
	inspectUnknownExit?: boolean;
	disabled?: boolean;
	onOpenShell?: () => Promise<void>;
	onTransitioningChange?(transitioning: boolean): void;
	onAvailabilityChange: (available: boolean, deadInput: boolean) => void;
	/** A person asked to choose this pane's conversation, so the actions show
	 *  even over a healthy session. */
	forceConversationSelection?: boolean;
	/** Withdraws that request, the only reason to ask over a live session. */
	onDismissSelection?(): void;
	placement?: SessionMessagePlacement;
	/** Something else replaces the runtime: show nothing and keep what a person
	 *  chose here, in case it fails. */
	suspended?: boolean;
	/** What shows while this has nothing to offer. */
	fallback?: ReactNode;
}) {
	const { agent, metadata, paneHealth, activity, accounts, conversationPeers } =
		useManagedAgentRecoveryBarState({ agentId, panelId, binding });
	const credentialSwitchTransition = useManagedCredentialSwitchTransition(
		agentId,
		agent?.pendingCredentialSwitch,
	);
	const [busy, setBusy] = useState(false);
	const [candidates, setCandidates] = useState<Conversation[] | null>(null);
	const [selectedConversationId, setSelectedConversationId] = useState("");
	const [failure, setFailure] = useState<RecoveryFailure | null>(null);
	const ownerKey =
		agent && binding
			? agentRuntimePresentationOwnerKey({ ...agent, runtimeBinding: binding })
			: undefined;
	const savedConversationId =
		(hmuxPaneConversationId(binding) ?? agent?.conversationId)?.trim() || "";
	const entry = managedAgentRecoveryEntry({
		hasAgent: Boolean(agent),
		hasBinding: Boolean(binding),
		activity,
		metadata,
		paneHealth,
		credentialSwitchTransition,
		inspectConfirmedExit,
		inspectUnknownExit,
	});
	const rehosting = usePaneActionPending(panelId, "rehost");
	// A census that cannot reach the Host offers no replacement: an explicit
	// recovery request is the only way to the actions while the Host is awaited.
	const reconnecting = entry.visible && entry.posture === "reconnecting";
	const recoveryNeeded = entry.visible && !reconnecting;
	const actionsVisible =
		!rehosting && (recoveryNeeded || forceConversationSelection);
	const reconnectingNotice = !rehosting && reconnecting && !actionsVisible;
	const visible = actionsVisible || reconnectingNotice;
	const actionDisabled = disabled || busy;
	// A conversation has one writer: while another Agent runs the saved one,
	// resuming it here would be refused, so a person chooses.
	const storedConversationId =
		forceConversationSelection || conversationPeers.length > 0
			? ""
			: savedConversationId;
	// The failed census observation that produced inputAllowed=false says
	// nothing about the mounted input; only a confirmed-dead or refusing Host
	// turns the pane's input into a shell escape.
	const deadInput =
		entry.visible &&
		!reconnecting &&
		managedAgentRecoveryHasDeadInput(metadata);
	const refreshConversationId = agent ? managedConversationId(agent) : undefined;
	const worktreePath = agent?.worktreePath;
	const provider = agent?.provider;
	let historyProfile: ReturnType<typeof conversationHistoryCredentialProfile>;
	let historyError: string | undefined;
	if (agent && actionsVisible && !storedConversationId) {
		try {
			historyProfile = conversationHistoryCredentialProfile({
				agent,
				accounts,
				remote: false,
			});
		} catch (error) {
			historyError = recoveryFailure(error).message;
		}
	}
	const historyReferenceId = historyProfile?.referenceId;
	const historyDirectory = historyProfile?.directory;

	// Availability is presentation output, not a new recovery request. Parent
	// renders must not clear a selected conversation or a failed action.
	useEffect(() => {
		onAvailabilityChange(visible, deadInput);
	}, [onAvailabilityChange, visible, deadInput]);

	useEffect(() => {
		let disposed = false;
		setCandidates(null);
		setSelectedConversationId("");
		setFailure(null);
		setBusy(false);
		if (!ownerKey || !worktreePath || !provider || !actionsVisible) {
			return;
		}
		if (storedConversationId) {
			return;
		}
		if (historyError) {
			setFailure({ message: historyError });
			return;
		}
		setBusy(true);
		const loadRecovery = Promise.resolve().then(() =>
			listConversations(
				worktreePath,
				provider,
				historyReferenceId && historyDirectory
					? { referenceId: historyReferenceId, directory: historyDirectory }
					: undefined,
			),
		);
		void loadRecovery
			.then((candidate) => {
				if (disposed) return;
				setCandidates(candidate);
			})
			.catch((error: unknown) => {
				if (disposed) return;
				setFailure(recoveryFailure(error));
			})
			.finally(() => {
				if (disposed) return;
				setBusy(false);
			});
		return () => {
			disposed = true;
		};
	}, [
		ownerKey,
		worktreePath,
		provider,
		panelId,
		actionsVisible,
		forceConversationSelection,
		storedConversationId,
		historyReferenceId,
		historyDirectory,
		historyError,
	]);

	const runRecovery = async (operation: () => Promise<void>) => {
		if (actionDisabled) return;
		setBusy(true);
		onTransitioningChange?.(true);
		setFailure(null);
		try {
			await operation();
		} catch (error) {
			setFailure(recoveryFailure(error));
		} finally {
			onTransitioningChange?.(false);
			setBusy(false);
		}
	};

	const recoverConversation = async (conversationId: string) => {
		if (!agent || !conversationId) return;
		await runRecovery(async () => {
			await recoverExitedManagedConversationPane({
				agentId: agent.id,
				panelId,
				target: { kind: "id", id: conversationId },
			});
		});
	};

	const startFreshConversation = async () => {
		await runRecovery(async () => {
			await startFreshManagedAgentPane(agentId, panelId);
			setCandidates(null);
			onAvailabilityChange(false, false);
		});
	};

	// The pane header's Refresh (resume this exact conversation on a new Host)
	// is one authority shared by its menu, the CLI and this notice.
	const refreshHost = async () => {
		await runRecovery(async () => {
			const result = await invokePaneAction(panelId, "refresh");
			if (!result.ok) {
				throw new ManagedCreateRejectedError(
					result.error.code,
					result.error.message,
				);
			}
			showToast(t("workspace.refresh.success"), { paneId: panelId });
		});
	};

	const resolvedConversationId =
		selectedConversationId || storedConversationId || refreshConversationId || "";
	const openLiveSession = async () => {
		if (!agent || !resolvedConversationId) return;
		await runRecovery(async () => {
			const opened = await openLiveConversationWriter({
				providerId: agent.provider,
				conversationId: resolvedConversationId,
			});
			if (!opened) {
				setFailure({
					message: t("sessions.recovery.openLiveSessionUnavailable"),
				});
			}
		});
	};

	if (!agent || !binding || !visible) return fallback;
	if (suspended) return null;
	const conversationId =
		selectedConversationId ||
		storedConversationId ||
		t("sessions.exactResume.selectionRequired");
	const hasExactConversationOption =
		storedConversationId !== "" || (candidates?.length ?? 0) > 0;
	const failureNotice = failure ? (
		<div className="space-y-1.5 text-destructive">
			<p>
				{t("sessions.exactResume.failureReason")}: {failure.message}
			</p>
			{failure.heldElsewhere && resolvedConversationId && (
				<Button
					type="button"
					size="xs"
					variant="outline"
					disabled={actionDisabled}
					onClick={() => void openLiveSession()}
				>
					{t("sessions.recovery.openLiveSession")}
				</Button>
			)}
		</div>
	) : null;

	if (reconnectingNotice) {
		return (
			<SessionMessage
				placement={placement}
				text={t("sessions.recovery.reconnecting")}
				actions={
					<Button
						size="xs"
						variant="outline"
						wrap
						title={
							refreshConversationId
								? t("workspace.refresh.description")
								: t("workspace.refresh.identityUnavailable")
						}
						disabled={actionDisabled || !refreshConversationId}
						onClick={() => void refreshHost()}
					>
						<RefreshCw className="size-3" /> {t("common.refresh")}
					</Button>
				}
			>
				{failureNotice}
			</SessionMessage>
		);
	}

	const choice = (
		<div className="@container/managed-recovery">
			<div className="flex flex-col gap-2">
				{!recoveryNeeded && (
					// First, so a short pane shows the way out without scrolling.
					<div className="flex items-start gap-2">
						<p className="min-w-0 flex-1 text-xs text-muted-foreground">
							{t("sessions.duplicates.repairEffect")}
						</p>
						{onDismissSelection && (
							<IconButton
								className="-my-1 -mr-1 shrink-0"
								title={t("common.cancel")}
								disabled={disabled}
								onClick={onDismissSelection}
							>
								<X />
							</IconButton>
						)}
					</div>
				)}
				{conversationPeers.length > 0 && (
					<Alert tone="warn">
						{t("sessions.duplicates.notice", {
							names: conversationPeers.map((peer) => peer.name).join(", "),
						})}
					</Alert>
				)}
				<div className="min-w-0 flex-1 space-y-1 text-xs">
					<div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-0.5 text-muted-foreground">
						<strong className="text-sidebar-foreground">
							{t("common.provider")}: {agent.provider}
						</strong>
						<span className="max-w-72 truncate">
							{t("sessions.exactResume.workingDirectory")}:{" "}
							{agent.worktreePath}
						</span>
						<span className="max-w-64 truncate">
							{t("common.conversationId")}: {conversationId}
						</span>
					</div>
					{candidates !== null && candidates.length > 0 && (
						<div className="flex min-w-0 items-center gap-2 @max-[360px]/managed-recovery:flex-col @max-[360px]/managed-recovery:items-stretch">
							{/* Allow long conversation labels to shrink within the row. */}
							<div className="min-w-0 flex-1">
							<SelectField
								aria-label={t("sessions.exactResume.conversationPickerLabel")}
								disabled={actionDisabled}
								value={selectedConversationId}
								onValueChange={(nextValue) => setSelectedConversationId(nextValue)}
							>
								<SelectOption value="">
									{t("sessions.exactResume.selectConversation")}
								</SelectOption>
								{candidates.map((candidate) => (
									<SelectOption key={candidate.id} value={candidate.id}>
										{candidate.title || candidate.id} · {candidate.id}
									</SelectOption>
								))}
							</SelectField>
							</div>
							<Button
								size="sm"
								wrap
								className="@max-[360px]/managed-recovery:self-end"
								disabled={actionDisabled || !selectedConversationId}
								onClick={() =>
									void recoverConversation(selectedConversationId)
								}
							>
								<Play className="size-3.5" />{" "}
								{t("sessions.recovery.resumeExactConversation")}
							</Button>
						</div>
					)}
					{candidates?.length === 0 && (
						<div className="flex items-center gap-2">
							<p className="text-muted-foreground">
								{t("sessions.exactResume.noRecoverableConversations")}
							</p>
						</div>
					)}
					{failureNotice}
				</div>
				{/* Exact resume keeps primary weight when it is available; otherwise
		    fresh start becomes the primary escape route. */}
				<div className="flex flex-wrap items-center justify-end gap-2">
					{onOpenShell && (
						<Button
							size="sm"
							wrap
							variant="ghost"
							disabled={actionDisabled}
							onClick={() => {
								if (actionDisabled) return;
								void onOpenShell().catch((error) => {
									setFailure(recoveryFailure(error));
								});
							}}
						>
							<SquareTerminal className="size-3.5" />{" "}
							{t("common.openShell")}
						</Button>
					)}
					<Button
						size="sm"
						wrap
						variant={hasExactConversationOption ? "secondary" : "default"}
						disabled={actionDisabled}
						onClick={() => void startFreshConversation()}
					>
						<Play className="size-3.5" /> {t("common.newConversation")}
					</Button>
					{storedConversationId && (
						<Button
							size="sm"
							wrap
							disabled={actionDisabled}
							onClick={() => void recoverConversation(storedConversationId)}
						>
							<Play className="size-3.5" />{" "}
							{t("sessions.recovery.resumeExactConversation")}
						</Button>
					)}
				</div>
			</div>
		</div>
	);
	// A status card has its own inset.
	if (placement === "card") return choice;
	return <DockedSessionMessage>{choice}</DockedSessionMessage>;
}
