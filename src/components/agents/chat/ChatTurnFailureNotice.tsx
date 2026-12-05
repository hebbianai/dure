import { X } from "lucide-react";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/icon-button";
import type { LatestTurnFailure } from "@/lib/agents/chat/turnFailureCause";
import {
	continuationTimeLabel,
	type TurnFailurePresentation,
	type TurnFailureRecovery,
} from "@/lib/agents/chat/turnFailureReason";
import { currentLang, t } from "@/lib/i18n";

/** Credential recoveries the owning pane can perform. Offered only for a
 * turn whose provider-reported failure justifies them; never inferred from a
 * generic failure. `switchAccount` is the pane-scoped switch to a
 * named other account (the same authority as the toolbar switcher), present
 * only when the pane has one; otherwise the banner offers account management. */
export interface ChatTurnFailureRecovery {
	readonly switchAccount?: {
		readonly targetName: string;
		readonly run: () => void;
	};
	readonly manageAccounts: () => void;
	readonly chooseAccount?: () => void;
	readonly signIn?: () => void;
	/** The failure on screen was already answered by an account handoff:
	 * say what moved where, and offer to resend the message that failed. */
	readonly handedOff?: {
		readonly fromName?: string;
		readonly toName: string;
		readonly resend?: () => void | Promise<void>;
	};
	/** The backend continues the failed turn on the same account at this
	 * Unix millisecond, after the limit resets. */
	readonly continuesAtMs?: number;
}

interface RecoveryAction {
	readonly label: string;
	readonly run: () => void;
}

/** The recoveries this composer can run, by kind: the pane's account
 * recoveries and the composer's own model picker. */
function recoveryActions(
	recovery: ChatTurnFailureRecovery | undefined,
	chooseModel: (() => void) | undefined,
): Partial<Record<TurnFailureRecovery, RecoveryAction>> {
	return {
		...(recovery?.signIn
			? {
					sign_in: {
						label: t("agents.chat.recovery.signIn"),
						run: recovery.signIn,
					},
				}
			: {}),
		...(recovery
			? {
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
				}
			: {}),
		...(chooseModel
			? {
					choose_model: {
						label: t("agents.chat.recovery.chooseModel"),
						run: chooseModel,
					},
				}
			: {}),
	};
}

function DismissButton({
	onClick,
	className,
}: {
	onClick: () => void;
	className: string;
}) {
	return (
		<IconButton
			title={t("common.close")}
			showTooltip={false}
			className={className}
			onClick={onClick}
		>
			<X aria-hidden="true" />
		</IconButton>
	);
}

/** What the composer says above its input after the latest turn failed:
 * where an account handoff moved the conversation, or the failure's
 * sentence with the recoveries it justifies that this composer can run.
 * Nothing when it offers none. */
export function ChatTurnFailureNotice({
	failure,
	presentation,
	recovery,
	chooseModel,
	onDismiss,
}: {
	/** The open failure: no turn runs and the person has not dismissed it. */
	failure: LatestTurnFailure | undefined;
	/** How it reads; absent once a handoff answered it. */
	presentation: TurnFailurePresentation | undefined;
	recovery: ChatTurnFailureRecovery | undefined;
	/** Opens the composer's model picker, when it has one. */
	chooseModel: (() => void) | undefined;
	onDismiss: (failureItemId: string) => void;
}) {
	if (!failure) return null;
	const handedOff = recovery?.handedOff;
	if (handedOff) {
		return (
			<ChatAlert className="mb-2 flex-wrap items-center" icon={false}>
				<span className="min-w-0 flex-1">
					{handedOff.fromName
						? t("agents.chat.recovery.handedOff", {
								from: handedOff.fromName,
								to: handedOff.toName,
							})
						: t("agents.chat.recovery.handedOffTo", { to: handedOff.toName })}
				</span>
				<div className="ml-auto flex flex-wrap justify-end gap-1">
					{handedOff.resend && (
						<Button
							type="button"
							size="xs"
							variant="outline"
							onClick={() => {
								// The session owns the visible error and any uncertain
								// request; this button never creates a retry itself.
								void Promise.resolve(handedOff.resend?.()).catch(() => {});
							}}
						>
							{t("agents.chat.recovery.resend")}
						</Button>
					)}
					<DismissButton
						className="-m-1 shrink-0"
						onClick={() => onDismiss(failure.itemId)}
					/>
				</div>
			</ChatAlert>
		);
	}
	const available = recoveryActions(recovery, chooseModel);
	const actions =
		presentation?.recoveries.flatMap((kind) => {
			const action = available[kind];
			return action ? [{ kind, ...action }] : [];
		}) ?? [];
	if (!presentation || actions.length === 0) return null;
	return (
		<ChatAlert className="mb-2 flex-wrap items-center">
			<span className="min-w-0 flex-1">
				{t(presentation.copy)}
				{recovery?.continuesAtMs !== undefined &&
					` ${t("agents.chat.recovery.continuesAt", {
						time: continuationTimeLabel(recovery.continuesAtMs, currentLang()),
					})}`}
			</span>
			<div className="ml-auto flex flex-wrap justify-end gap-1">
				{actions.map((action) => (
					<Button
						key={action.kind}
						type="button"
						size="xs"
						variant="outline"
						onClick={action.run}
					>
						{action.label}
					</Button>
				))}
				<DismissButton
					className="-m-1 shrink-0 text-destructive hover:text-destructive"
					onClick={() => onDismiss(failure.itemId)}
				/>
			</div>
		</ChatAlert>
	);
}
