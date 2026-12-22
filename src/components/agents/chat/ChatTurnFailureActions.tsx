import {
	createContext,
	type ReactNode,
	useContext,
	useMemo,
	useState,
} from "react";
import { Button } from "@/components/ui/button";
import type { RecoveryHold } from "@/lib/agents/accountRecoveryContract";
import type {
	StructuredAgentPaneMoveSideV1,
	StructuredAgentPaneMoveV1,
	StructuredAgentPaneRecoveryHeld,
} from "@/lib/agents/chat/structuredAgentPaneSurface";
import type { AgentChatTurnBlock } from "@/lib/agents/chat/agentChatProjection";
import type {
	AgentTimelineFailureV1,
	TurnFailurePresentation,
	TurnFailureRecovery,
} from "@/lib/agents/chat/turnFailureReason";
import { turnRetryInput } from "@/lib/agents/chat/turnFailureRetry";
import { currentLang, t } from "@/lib/i18n";
import { checkForAppUpdatesInSettings } from "@/lib/platform/updater";
import { CHAT_QUIET_ACTION } from "@/lib/ui/chatQuietAction";
import { clockTimeLabel } from "@/lib/ui/clockTime";

/** Credential recoveries the owning pane can perform. Offered only for a
 * turn whose provider-reported failure justifies them; never inferred from a
 * generic failure. `switchAccount` is the pane-scoped switch to a
 * named other account (the same authority as the toolbar switcher), present
 * only when the pane has one; otherwise the pane offers account management. */
export interface ChatTurnFailureRecovery {
	readonly switchAccount?: {
		readonly targetName: string;
		readonly run: () => void;
	};
	readonly manageAccounts: () => void;
	readonly chooseAccount?: () => void;
	readonly signIn?: () => void;
	/** The failure on screen was already answered by a move to another
	 * account, which the conversation's own notice says: it offers nothing
	 * more. */
	readonly answered?: boolean;
	/** The backend continues the failed turn on the same account at this
	 * Unix millisecond, after the limit resets. */
	readonly continuesAtMs?: number;
	/** Why recovery keeps the conversation on its own account while it
	 * waits, and that account's name. */
	readonly held?: StructuredAgentPaneRecoveryHeld;
	/** Every account move recovery made, by the failed item it answered. */
	readonly moves?: ReadonlyMap<string, StructuredAgentPaneMoveV1>;
}

/** Requests to open the composer's model picker: a count that grows by one
 * per request, so the picker opens once for each. */
export interface ChatModelPicker {
	readonly request: number;
	readonly open: () => void;
}

interface ChatTurnFailureSurface {
	readonly recovery: ChatTurnFailureRecovery | undefined;
	/** None where the composer below has no model pill to open. */
	readonly modelPicker: ChatModelPicker | undefined;
	readonly latestFailure: AgentTimelineFailureV1 | null;
	/** Resends a transient failed turn once through the conversation's queue. */
	readonly retryTurn:
		| ((failureItemId: string, userInput: string) => void)
		| undefined;
}

const ChatTurnFailureSurfaceContext =
	createContext<ChatTurnFailureSurface | null>(null);

function useModelPickerRequests(): ChatModelPicker {
	const [request, setRequest] = useState(0);
	return useMemo(
		() => ({ request, open: () => setRequest((count) => count + 1) }),
		[request],
	);
}

/** What a transcript and the composer below it share about a failed turn:
 * the pane's recoveries, and one model picker the failure's "Choose another
 * model…" and the composer's own `/model` both open. A surface that does not
 * own the Agent's launch selection offers no picker. */
export function ChatTurnFailureSurfaceProvider({
	recovery,
	offersModelPicker = false,
	latestFailure = null,
	retryTurn,
	children,
}: {
	recovery?: ChatTurnFailureRecovery;
	offersModelPicker?: boolean;
	latestFailure?: AgentTimelineFailureV1 | null;
	retryTurn?: (failureItemId: string, userInput: string) => void;
	children: ReactNode;
}) {
	const requests = useModelPickerRequests();
	const modelPicker = offersModelPicker ? requests : undefined;
	const value = useMemo(
		() => ({ recovery, modelPicker, latestFailure, retryTurn }),
		[recovery, modelPicker, latestFailure, retryTurn],
	);
	return (
		<ChatTurnFailureSurfaceContext.Provider value={value}>
			{children}
		</ChatTurnFailureSurfaceContext.Provider>
	);
}

/** The account move recovery made for one failed item, when it made one. */
export function useChatRecoveryMove(
	itemId: string | undefined,
): StructuredAgentPaneMoveV1 | undefined {
	const surface = useContext(ChatTurnFailureSurfaceContext);
	return itemId === undefined
		? undefined
		: surface?.recovery?.moves?.get(itemId);
}

/** A move in the words of the turn it answered: both accounts, and the
 * organization they share once, or each one's when they differ. */
export function recoveryMoveText(move: StructuredAgentPaneMoveV1): string {
	if (move.sharedOrganization !== null) {
		return t("agents.chat.recovery.movedWithin", {
			from: move.from.account,
			to: move.to.account,
			organization: move.sharedOrganization,
		});
	}
	const side = ({ account, organization }: StructuredAgentPaneMoveSideV1) =>
		organization === null
			? t("agents.chat.recovery.moveSideUnknown", { account })
			: t("agents.chat.recovery.moveSide", { account, organization });
	return t("agents.chat.recovery.moved", {
		from: side(move.from),
		to: side(move.to),
	});
}

/** The composer's model picker requests: its surface's, or its own when it
 * stands alone. */
export function useChatModelPicker(): ChatModelPicker {
	const surface = useContext(ChatTurnFailureSurfaceContext);
	const own = useModelPickerRequests();
	return surface?.modelPicker ?? own;
}

/** Why recovery keeps a waiting conversation on its account, as Chat notes
 * it. */
const HELD_CHAT_TEXT: Readonly<Record<RecoveryHold, string>> = {
	pinned: "agents.chat.recovery.heldPinned",
	unlisted: "agents.chat.recovery.heldUnlisted",
	other_organization: "agents.chat.recovery.heldOtherOrganization",
};

interface RecoveryAction {
	readonly label: string;
	readonly run: () => void;
}

function accountActions(
	recovery: ChatTurnFailureRecovery | undefined,
): Partial<Record<TurnFailureRecovery, RecoveryAction>> {
	if (!recovery) return {};
	return {
		...(recovery.signIn
			? {
					sign_in: {
						label: t("agents.chat.recovery.signIn"),
						run: recovery.signIn,
					},
				}
			: {}),
		switch_account: recovery.switchAccount
			? {
					label: t("agents.chat.recovery.switchTo", {
						name: recovery.switchAccount.targetName,
					}),
					run: recovery.switchAccount.run,
				}
			: {
					label: t(
						recovery.chooseAccount
							? "agents.chat.recovery.chooseAccount"
							: "agents.chat.recovery.manageAccounts",
					),
					run: recovery.chooseAccount ?? recovery.manageAccounts,
				},
	};
}

/** What the latest failed turn offers beneath its sentence: the recoveries
 * its failure justifies that this surface can run, as quiet buttons, unless
 * a move to another account already answered it; and when the failed turn
 * continues by itself. Nothing when there is none of these. */
export function ChatTurnFailureActions({
	failure,
	turn,
}: {
	failure: TurnFailurePresentation & { readonly itemId?: string };
	turn?: Pick<
		AgentChatTurnBlock,
		"state" | "failure" | "rows" | "assistantMarkdown"
	>;
}) {
	const surface = useContext(ChatTurnFailureSurfaceContext);
	const recovery = surface?.recovery;
	const retryInput = turn ? turnRetryInput(turn, surface?.latestFailure) : null;
	const failureItemId = failure.itemId;
	const retryTurn = surface?.retryTurn;
	const available: Partial<Record<TurnFailureRecovery, RecoveryAction>> = {
		...accountActions(recovery),
		...(surface?.modelPicker
			? {
					choose_model: {
						label: t("agents.chat.recovery.chooseModel"),
						run: surface.modelPicker.open,
					},
				}
			: {}),
		// The same check the model picker's footer runs: Settings > General
		// reports its outcome.
		check_updates: {
			label: t("settings.general.appUpdates.check"),
			run: checkForAppUpdatesInSettings,
		},
		...(retryInput && failureItemId && retryTurn
			? {
					retry: {
						label: t("common.retry"),
						run: () => retryTurn(failureItemId, retryInput),
					},
				}
			: {}),
	};
	const actions = recovery?.answered
		? []
		: failure.recoveries.flatMap((kind) => {
				const action = available[kind];
				return action ? [{ kind, ...action }] : [];
			});
	const held = recovery?.held;
	const notes = [
		held &&
			recovery?.continuesAtMs !== undefined &&
			t(HELD_CHAT_TEXT[held.reason], { account: held.account }),
		recovery?.continuesAtMs !== undefined &&
			t("agents.chat.recovery.continuesAt", {
				time: clockTimeLabel(recovery.continuesAtMs, currentLang()),
			}),
	].filter((note): note is string => typeof note === "string");
	if (actions.length === 0 && notes.length === 0) return null;
	return (
		<div
			data-turn-failure-actions
			className="mt-1.5 flex basis-full flex-wrap items-center gap-1.5"
		>
			{notes.map((note) => (
				<span key={note}>{note}</span>
			))}
			{actions.map((action) => (
				<Button
					key={action.kind}
					type="button"
					size="xs"
					variant="outline"
					className={CHAT_QUIET_ACTION}
					onClick={action.run}
				>
					{action.label}
				</Button>
			))}
		</div>
	);
}
