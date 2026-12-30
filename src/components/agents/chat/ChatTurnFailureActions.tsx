import {
	createContext,
	type ReactNode,
	useContext,
	useMemo,
	useState,
} from "react";
import { goesOnElsewhereText } from "@/components/team/AgentContinuesLine";
import { Button } from "@/components/ui/button";
import type { RecoveryFault, RecoveryHold } from "@/lib/agents/accountRecoveryContract";
import type {
	StructuredAgentPaneMoveSideV1,
	StructuredAgentPaneMoveV1,
	StructuredAgentPaneRecoveryHeld,
} from "@/lib/agents/chat/structuredAgentPaneSurface";
import {
	type FailureLimit,
	stoppedByLimit,
	type TurnFailurePresentation,
	type TurnFailureRecovery,
} from "@/lib/agents/chat/turnFailureReason";
import { PROVIDERS } from "@/lib/agents/providerCatalog";
import { currentLang, resolveText, t } from "@/lib/i18n";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import { checkForAppUpdatesInSettings } from "@/lib/platform/updater";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import { cloudProvider } from "@/lib/work/cloudPlace";
import { CHAT_QUIET_ACTION } from "@/lib/ui/chatQuietAction";
import { clockTimeLabel } from "@/lib/ui/clockTime";
import { cn } from "@/lib/utils";
import type { Provider } from "@/types";

/** Credential recoveries the owning pane can perform. Offered only for a
 * turn whose provider-reported failure justifies them; never inferred from a
 * generic failure. `switchAccount` is the pane-scoped switch to a
 * named other account (the same authority as the toolbar switcher), present
 * only when the pane has one; `chooseAccount` opens the full account picker
 * alongside it (or alone when no recommended target exists); otherwise the
 * pane offers account management. */
export interface ChatTurnFailureRecovery {
	readonly switchAccount?: {
		readonly targetName: string;
		readonly run: () => void;
	};
	readonly manageAccounts?: () => void;
	readonly chooseAccount?: () => void;
	/** Signs the Agent's login in again; the label names it, and its computer
	 * when that is another one. */
	readonly signIn?: { readonly label: string; readonly run: () => void };
	/** The failure on screen was already answered by a move to another
	 * account, which the conversation's own notice says: it offers nothing
	 * more. */
	readonly answered?: boolean;
	/** The limit that stopped the latest failed turn (#4493). */
	readonly limit?: FailureLimit;
	/** The backend continues the failed turn on the same account at this
	 * Unix millisecond, after the limit resets. */
	readonly continuesAtMs?: number;
	/** The other provider it goes on with then, since that one's limit resets
	 * before its own (#2857). */
	readonly continuesOn?: { readonly from: Provider; readonly to: Provider };
	/** The backend repairs the latest failed turn by itself after a passing
	 * fault (#4529): the wait, once it has set one. */
	readonly repairs?: { readonly atMs?: number; readonly fault?: RecoveryFault };
	/** Why recovery keeps the conversation on its own account while it
	 * waits, and that account's name. */
	readonly held?: StructuredAgentPaneRecoveryHeld;
	/** Every account move recovery made, by the failed item it answered. */
	readonly moves?: ReadonlyMap<string, StructuredAgentPaneMoveV1>;
	/** Goes on with another provider's login as the same agent, once no
	 * account of its own has room (#2857). The person's press moves this
	 * agent alone; while it is `moving`, every action here waits for its
	 * receipt. */
	readonly goOnWith?: {
		readonly provider: Provider;
		/** The login's name, once another login couldn't take the agent. */
		readonly account?: string;
		readonly moving: boolean;
		readonly run: () => void;
	};
	/** Goes on with a model that has room on the same login, named by the
	 * button (#4621). `failed` is why the last press didn't change it. */
	readonly goOnWithModel?: {
		readonly name: string;
		readonly moving: boolean;
		/** Something else replaces the agent's runtime now. */
		readonly blocked?: true;
		/** The model changes later, and after what. There is nothing to press. */
		readonly waits?: string;
		readonly failed?: string;
		readonly run: () => void;
	};
	/** Why the person's press didn't move the agent, said on this line. One
	 * not `failed` may still go ahead, so its reason stands alone. */
	readonly moveFailure?: {
		readonly provider: Provider;
		readonly reason: string;
		readonly failed: boolean;
	};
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
	/** What "Choose another model…" does: that picker, or the surface's own
	 * place for it. */
	readonly chooseModel: (() => void) | undefined;
	/** Sends the latest failed turn's message again; none while the session
	 * cannot, or once it did. */
	readonly resend: (() => void) | undefined;
	/** The message that began the latest failed turn, where that turn has
	 * nothing to send again because it held a message its sender deleted
	 * (`failedTurnHeldDeleted`). */
	readonly heldDeleted: string | undefined;
	/** The messages whose delivery Dure could not confirm that the session
	 * can send again now (`unconfirmedToSendAgain`), and the send. */
	readonly sendAgainFor: ReadonlySet<string> | undefined;
	/** Messages whose copies already stand in the conversation or queue. */
	readonly sentAgain: ReadonlySet<string> | undefined;
	readonly sendAgain: ((clientMessageId: string) => void) | undefined;
	readonly goOn: ChatGoOn | undefined;
	/** Its latest failed turn stands in a box among the messages. */
	readonly boxed: boolean;
}

/** Tells the agent to go on from where it stopped (#4550). */
export interface ChatGoOn {
	readonly run: () => void;
	/** It was told, or is being told. */
	readonly told: boolean;
	/** Why the last press didn't reach it. */
	readonly note?: string;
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
	openModelPicker,
	resend,
	heldDeleted,
	goOn,
	boxed = false,
	sendAgainFor,
	sentAgain,
	sendAgain,
	children,
}: {
	recovery?: ChatTurnFailureRecovery;
	offersModelPicker?: boolean;
	/** Where a surface without a composer of the Agent chooses its model. */
	openModelPicker?: () => void;
	resend?: () => void;
	heldDeleted?: string;
	goOn?: ChatGoOn;
	boxed?: boolean;
	sendAgainFor?: ReadonlySet<string>;
	sentAgain?: ReadonlySet<string>;
	sendAgain?: (clientMessageId: string) => void;
	children: ReactNode;
}) {
	const requests = useModelPickerRequests();
	const modelPicker = offersModelPicker ? requests : undefined;
	const chooseModel = openModelPicker ?? modelPicker?.open;
	const value = useMemo(
		() => ({ recovery, modelPicker, chooseModel, resend, heldDeleted, goOn, boxed, sendAgainFor, sentAgain, sendAgain }),
		[recovery, modelPicker, chooseModel, resend, heldDeleted, goOn, boxed, sendAgainFor, sentAgain, sendAgain],
	);
	return (
		<ChatTurnFailureSurfaceContext.Provider value={value}>
			{children}
		</ChatTurnFailureSurfaceContext.Provider>
	);
}

/** Sends the message `clientMessageId` again, whose delivery Dure could not
 * confirm: the surface's send, or none unless that message is the one its
 * session can send again now. */
export function useSendUnconfirmedAgain(
	clientMessageId: string | null | undefined,
): (() => void) | undefined {
	const surface = useContext(ChatTurnFailureSurfaceContext);
	const sendAgain = surface?.sendAgain;
	return sendAgain && clientMessageId && surface.sendAgainFor?.has(clientMessageId)
		? () => sendAgain(clientMessageId)
		: undefined;
}

/** The one model whose own limit the surface's latest failed turn reached. */
export function useLimitedModel(): string | undefined {
	return useContext(ChatTurnFailureSurfaceContext)?.recovery?.limit?.model;
}

/** A failed turn with what `recovery` knows of the limit that stopped it. One
 * time is enough: when it goes on by itself, which the actions say, else when
 * the limit resets. */
export function limitedTurnFailure<T extends TurnFailurePresentation>(
	failure: T,
	recovery: ChatTurnFailureRecovery | undefined,
): T {
	const limit = recovery?.limit;
	if (!limit) return failure;
	const said = { ...failure, ...stoppedByLimit(failure, limit, currentLang()) };
	return limit.resetsAtMs !== undefined && recovery.continuesAtMs !== undefined
		? { ...said, detail: undefined }
		: said;
}

/** The latest failed turn as its surface words it. */
export function useLatestTurnFailure<T extends TurnFailurePresentation>(
	failure: T | undefined,
): T | undefined {
	const recovery = useContext(ChatTurnFailureSurfaceContext)?.recovery;
	return failure && limitedTurnFailure(failure, recovery);
}

/** A failed turn as the box of an agent's own Chat holds it: the `latest` one
 * with Go on where there is nothing else to press, an earlier one with its own
 * recoveries alone; none where the surface draws no box. Never Go on after a
 * message nobody confirmed: an agent without it would go on with older work. */
export function useBoxedTurnFailure(
	failure: (TurnFailurePresentation & { readonly failedAtMs: number }) | undefined,
	latest: boolean,
): (TurnFailurePresentation & { readonly failedAtMs?: number }) | undefined {
	const surface = useContext(ChatTurnFailureSurfaceContext);
	if (!failure || !surface?.boxed) return undefined;
	const { failedAtMs, ...said } = failure;
	return {
		...said,
		// One time is enough: when it goes on, else when it stopped.
		...(surface.recovery?.limit?.resetsAtMs === undefined && { failedAtMs }),
		recoveries: latest && !said.unconfirmed ? [...said.recoveries, "go_on"] : said.recoveries,
	};
}

/** How the backend repairs the latest failed turn by itself (#4529); its wait
 * where no line beside the conversation says it (`boxed`). */
export function useTurnRepairs(): ChatTurnFailureRecovery["repairs"] {
	const surface = useContext(ChatTurnFailureSurfaceContext);
	const repairs = surface?.recovery?.repairs;
	return repairs && !surface?.boxed ? {} : repairs;
}

/** What a failed turn's sentence leaves out, on a line of its own; the
 * provider's own words in its tooltip where Dure's took their place. */
export function TurnFailureDetailLine({
	failure,
	className,
}: {
	failure: TurnFailurePresentation;
	className: string;
}) {
	return failure.detail ? (
		<span
			data-selectable
			title={failure.said && resolveText(failure.said)}
			className={cn("mt-0.5 basis-full break-words", className)}
		>
			{resolveText(failure.detail)}
		</span>
	) : null;
}

/** How to decide on a message nobody confirmed, in the box of its turn: the
 * person alone can see whether the agent answered it. Nothing once it was sent
 * again, until the new message shows. */
export function UnconfirmedTurnAdvice({
	failure,
	clientMessageId,
}: {
	failure: TurnFailurePresentation | undefined;
	/** The message that began the turn. */
	clientMessageId?: string | null;
}) {
	const sendAgain = useSendUnconfirmedAgain(clientMessageId);
	const sentAgain = useContext(ChatTurnFailureSurfaceContext)?.sentAgain;
	return failure?.unconfirmed && !(clientMessageId && sentAgain?.has(clientMessageId)) ? (
		<span className="mt-0.5 basis-full text-pretty text-muted-foreground">
			{t(sendAgain ? "agents.chat.turnFailure.sendAgainIfUnanswered" : "agents.chat.turnFailure.writeAgainIfUnanswered")}
		</span>
	) : null;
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
	outside_group: "agents.chat.recovery.heldOutsideGroup",
	other_organization: "agents.chat.recovery.heldOtherOrganization",
	project_accounts: "agents.chat.recovery.heldProjectAccounts",
};

interface RecoveryAction {
	readonly label: string;
	readonly run: () => void;
	readonly disabled?: boolean;
	/** What the press means before it, or why it didn't move, in a quiet
	 * line after the row's buttons. */
	readonly note?: string;
}

function accountActions(
	recovery: ChatTurnFailureRecovery | undefined,
): Partial<Record<TurnFailureRecovery, RecoveryAction>> {
	if (!recovery) return {};
	const pick = recovery.chooseAccount ?? recovery.manageAccounts;
	return {
		...(recovery.signIn
			? { sign_in: recovery.signIn }
			: {}),
		...(recovery.switchAccount
			? {
					switch_account: {
						label: t("agents.chat.recovery.switchTo", {
							name: recovery.switchAccount.targetName,
						}),
						run: recovery.switchAccount.run,
					},
				}
			: pick && {
					switch_account: {
						label: t(
							recovery.chooseAccount
								? "agents.chat.recovery.chooseAccount"
								: "agents.chat.recovery.manageAccounts",
						),
						run: pick,
					},
				}),
	};
}

/** What the latest failed turn offers beneath its sentence: the recoveries
 * its failure justifies that this surface can run, as quiet buttons, unless
 * a move to another account already answered it; and when the failed turn
 * continues by itself. `children` are the surface's own ways on, last in the
 * row. Nothing when there is none of these. */
export function ChatTurnFailureActions({
	failure,
	clientMessageId,
	onStep,
	children,
}: {
	failure?: Pick<TurnFailurePresentation, "recoveries">;
	/** The message that began the failed turn. */
	clientMessageId?: string | null;
	/** The person goes to do the step that a cloud start waits for. */
	onStep?: () => void;
	children?: ReactNode;
}) {
	const surface = useContext(ChatTurnFailureSurfaceContext);
	const recovery = surface?.recovery;
	const sendAgain = useSendUnconfirmedAgain(clientMessageId);
	const environments = cloudProvider("codex")?.environments?.setup;
	const available: Partial<Record<TurnFailureRecovery, RecoveryAction>> = {
		...accountActions(recovery),
		...(surface?.chooseModel
			? {
					choose_model: {
						label: t("agents.chat.recovery.chooseModel"),
						run: surface.chooseModel,
					},
				}
			: {}),
		...(surface?.resend
			? { retry: { label: t("common.retry"), run: surface.resend } }
			: {}),
		...(sendAgain && {
			send_again: { label: t("team.notDelivered.sendAgain"), run: sendAgain },
		}),
		...(environments && {
			set_up_environment: {
				label: t("agents.chat.cloudStep.setUp"),
				run: () => void openExternalUrl(environments),
			},
		}),
		...(surface?.goOn
			? {
					go_on: {
						label: t("agents.chat.recovery.goOn"),
						run: surface.goOn.run,
						disabled: surface.goOn.told,
						note: surface.goOn.note,
					},
				}
			: {}),
		// The same check the model picker's footer runs: Settings > General
		// reports its outcome.
		check_updates: {
			label: t("settings.general.appUpdates.check"),
			run: checkForAppUpdatesInSettings,
		},
	};
	const goOnWith = recovery?.goOnWith;
	const moving = goOnWith?.moving === true;
	const moveFailure =
		recovery?.moveFailure &&
		(recovery.moveFailure.failed
			? t("agents.chat.recovery.goOnWithFailed", {
					provider: PROVIDERS[recovery.moveFailure.provider].label,
					reason: recovery.moveFailure.reason,
				})
			: recovery.moveFailure.reason);
	const goOnWithActions = goOnWith
		? [
				{
					kind: "go_on_with",
					label: t(
						moving
							? "agents.chat.recovery.goOnWithMoving"
							: goOnWith.account
								? "agents.chat.recovery.goOnWithAccount"
								: "agents.chat.recovery.goOnWith",
						{ provider: PROVIDERS[goOnWith.provider].label, account: goOnWith.account ?? "" },
					),
					run: goOnWith.run,
					...(!moveFailure && {
						note: t("agents.chat.recovery.goOnWithNote", {
							provider: PROVIDERS[goOnWith.provider].label,
						}),
					}),
				},
			]
		: [];
	const withModel = recovery?.goOnWithModel;
	const goOnWithModelActions = withModel && withModel.waits === undefined
		? [
				{
					kind: "go_on_with_model",
					label: t(
						withModel.moving
							? "agents.chat.recovery.goOnWithModelMoving"
							: "agents.chat.recovery.goOnWithModel",
						{ model: withModel.name },
					),
					run: withModel.run,
					disabled: withModel.moving || withModel.blocked === true,
					note: withModel.failed,
				},
			]
		: [];
	const ways = (failure?.recoveries ?? []).filter((kind) => available[kind]);
	const others = ways.filter((kind) => kind !== "go_on");
	const otherWay = others.length > 0 || goOnWith !== undefined || withModel !== undefined || recovery?.continuesAtMs !== undefined;
	const failureActions = (otherWay ? others : ways).flatMap((kind) => {
		const action = available[kind];
		// The model with room is named already.
		if (!action || (kind === "choose_model" && withModel && withModel.waits === undefined)) return [];
		const menu =
			kind === "switch_account" &&
			recovery?.switchAccount &&
			recovery.chooseAccount;
		const step = kind === "set_up_environment" || kind === "sign_in";
		return [
			{
				kind,
				...action,
				...(onStep &&
					step && {
						run: () => {
							onStep();
							action.run();
						},
					}),
			},
			...(menu
				? [
						{
							kind: "choose_account",
							label: t("agents.chat.recovery.chooseAccount"),
							run: menu,
						},
					]
				: []),
		];
	});
	const actions = recovery?.answered
		? []
		: // With no account of its own left with room, the move is the step that
			// works now. It keeps its place in every state, so that no button
			// moves under a press.
			[...goOnWithModelActions, ...goOnWithActions, ...failureActions];
	const held = recovery?.held;
	// Why no button sends the turn's message again: a sentence, so the
	// buttons start below it.
	const heldDeleted =
		clientMessageId && surface?.heldDeleted === clientMessageId
			? t("agents.chat.turnFailure.heldDeleted")
			: undefined;
	const projectAccountsHold = held?.reason === "project_accounts";
	const heldProject = held?.project ?? t("automations.project");
	const projectAccountsNote = projectAccountsHold && held?.detail
        ? [held.detail, recovery?.continuesAtMs!==undefined && t("agents.chat.recovery.continuesAt",{
            time: clockTimeLabel(recovery.continuesAtMs,currentLang()),
        })].filter(Boolean).join(" ")
        : projectAccountsHold
		? recovery?.continuesAtMs !== undefined
			? t("agents.chat.recovery.heldProjectAccountsAt", {
					project: heldProject,
					time: clockTimeLabel(recovery.continuesAtMs, currentLang()),
				})
			: t("agents.chat.recovery.heldProjectAccounts", {
					project: heldProject,
				})
		: undefined;
	const notes = [
		projectAccountsNote,
		!projectAccountsHold &&
			held &&
			recovery?.continuesAtMs !== undefined &&
			(held.detail
				? `${t(HELD_CHAT_TEXT[held.reason], { account: held.account })} ${held.detail}`
				: t(HELD_CHAT_TEXT[held.reason], { account: held.account })),
		!projectAccountsHold &&
			recovery?.continuesAtMs !== undefined &&
				(recovery.continuesOn
					? goesOnElsewhereText(recovery.continuesOn, recovery.continuesAtMs)
					: t("agents.chat.recovery.continuesAt", {
							time: clockTimeLabel(recovery.continuesAtMs, currentLang()),
						})),
		!recovery?.answered && withModel?.waits,
		// Why a move failed stands before the buttons, which are what to do now.
		!recovery?.answered && moveFailure,
		!recovery?.answered && heldDeleted,
	].filter((note): note is string => typeof note === "string");
	const projectAccountsAction: (RecoveryAction & { readonly kind: string })[] =
		projectAccountsHold && !recovery?.answered
			? [
					{
						kind: "project_accounts",
						label: t("settings.projectAccounts.link"),
						run: () =>
							openSettingsPage("agents", {
								...(held.profileId ? { server: held.profileId } : {}),
								...(held.projectId
									? { projectAccountsProject: held.projectId }
									: {}),
							}),
					},
				]
			: [];
	const allActions = [...actions, ...projectAccountsAction];
	const actionNotes = allActions.flatMap((action: RecoveryAction) =>
		action.note ? [action.note] : [],
	);
	if (allActions.length === 0 && notes.length === 0 && !children) return null;
	return (
		<div
			data-turn-failure-actions
			className="mt-2 flex basis-full flex-wrap items-center gap-1.5"
		>
			{notes.map((note) => (
				// What it waits for, or why it didn't move, is a sentence: the
				// buttons start below it.
				<span
					key={note}
					className={cn(
						"text-muted-foreground",
						(note === withModel?.waits ||
							note === moveFailure ||
							note === heldDeleted ||
							note === projectAccountsNote ||
							recovery?.continuesAtMs !== undefined) &&
							"basis-full",
					)}
				>
					{note}
				</span>
			))}
			{allActions.map((action: RecoveryAction & { readonly kind: string }) => (
				<Button
					key={action.kind}
					type="button"
					size="xs"
					variant="outline"
					wrap
					className={CHAT_QUIET_ACTION}
					disabled={moving || action.disabled}
					onClick={action.run}
				>
					{action.label}
				</Button>
			))}
			{children}
			{actionNotes.map((note) => (
				<span key={note} className="text-muted-foreground">
					{note}
				</span>
			))}
		</div>
	);
}
