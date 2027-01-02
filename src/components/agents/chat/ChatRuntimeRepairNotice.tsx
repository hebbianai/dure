import { useState } from "react";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import {
	CopyFailureDetailsButton,
	FailureDetailsPanel,
	ViewFailureDetailsButton,
} from "@/components/common/FailureDetails";
import { Button } from "@/components/ui/button";
import type {
	AgentRuntimeRepairChange,
	AgentRuntimeRepairPresentationV1,
	AgentRuntimeRepairStep,
} from "@/lib/agents/agentRuntimeRepair";
import { parkedCheckWords } from "@/lib/agents/ownLoginCause";
import { t } from "@/lib/i18n";

/** A runtime change that did not start the session, as its owning surface
 * hands it to the composer: what to show, and how each way on runs there. */
export interface ChatRuntimeRepairView
	extends AgentRuntimeRepairPresentationV1 {
	/** Names the login `sign_in` signs in; for a surface that offers it. */
	readonly signInLabel?: string;
	openHolder?(agentId: string): void;
	removeSource?(successorId: string): void;
	run(step: AgentRuntimeRepairStep): void;
}

const CHANGE_SENTENCE: Record<AgentRuntimeRepairChange | "unknown", string> = {
	account: "agents.chat.runtimeRepair.account",
	view: "agents.chat.runtimeRepair.view",
	settings: "agents.chat.runtimeRepair.settings",
	folder: "agents.chat.runtimeRepair.folder",
	restart: "agents.chat.runtimeRepair.restart",
	unknown: "agents.chat.runtimeRepair.unknown",
};

const CAUSE_SENTENCE = {
	sign_in: "agents.chat.runtimeRepair.signInCause",
	start: "agents.chat.runtimeRepair.startCause",
} as const;

/** The strip that heads the composer while a runtime change did not start
 * the session: which change, why in words, and the ways on that can work.
 * The codes stay behind the details controls, as on the other recovery
 * bars. */
export function ChatRuntimeRepairNotice({
	view,
	restartReason,
	disabled,
}: {
	view: ChatRuntimeRepairView;
	restartReason?: string;
	disabled: boolean;
}) {
	const [detailsOpen, setDetailsOpen] = useState(false);
	const {
		change,
		cause,
		check,
		account,
		previousAccount,
		steps,
		resuming,
		resumeFailed,
		resumeReason,
		details,
		signInLabel,
		run,
	} = view;
	const restores =
		steps.includes("resume") && change !== "restart" && !resumeFailed;
	// What is next once a check is fixed: a switch switches again; a failed
	// Resume, or any other change, resumes. A change that can't be named might
	// be a switch, whose Resume goes back: it says to try again.
	const next = resumeFailed
		? "resume"
		: change === "account"
			? "switch"
			: change
				? "resume"
				: undefined;
	// Once a Resume failed, the cause is the Resume's, and its words follow.
	const said = [
		cause === "start" && restartReason && !resumeFailed
			? restartReason
			: (check && parkedCheckWords(check, { account, next })) ||
				(cause && t(CAUSE_SENTENCE[cause])),
		resumeFailed &&
			(resumeReason
				? t("agents.chat.resumeFailed", { reason: resumeReason })
				: t("agents.chat.runtimeRepair.resumeFailed")),
		restores &&
			(change === "account" && previousAccount
				? t("agents.chat.runtimeRepair.restoresOn", {
						account: previousAccount,
					})
				: t("agents.chat.runtimeRepair.restores")),
	].filter(Boolean);
	const label: Record<AgentRuntimeRepairStep, string> = {
		resume: t(
			resuming ? "agents.chat.resumingSession" : "agents.chat.resumeSession",
		),
		sign_in: signInLabel ?? t("agents.chat.recovery.signIn"),
		choose_account: t("agents.chat.runtimeRepair.chooseAccount"),
	};
	const { conversationHolder, continuedIn } = view;
	const holder = conversationHolder ?? continuedIn;
	const title = (
		<span data-selectable className="block break-words">
			{continuedIn
				? t("terminal.recovery.continuesBody", { name: continuedIn.name })
				: conversationHolder
					? t("agents.chat.runtimeRepair.heldWake", { name: conversationHolder.name })
					: view.conversationHolderSessionId
						? t("agents.chat.runtimeRepair.heldWakeUnnamed")
						: t(CHANGE_SENTENCE[change ?? "unknown"])}
		</span>
	);
	const actions = (
		<div className="-my-1 ml-auto flex max-w-full flex-wrap items-center justify-end gap-1.5">
			{holder && view.openHolder && (
				<Button
					type="button"
					size="xs"
					variant={continuedIn ? "outline" : "attention"}
					wrap
					onClick={() => view.openHolder?.(holder.agentId)}
				>
					{t("work.recoveryRisk.openAgent", { name: holder.name })}
				</Button>
			)}
			{continuedIn && view.removeSource && (
				<Button
					type="button"
					size="xs"
					variant="outline"
					wrap
					disabled={disabled}
					onClick={() => view.removeSource?.(continuedIn.agentId)}
				>
					{t("common.remove")}
				</Button>
			)}
			{steps.map((step, index) => (
				<Button
					key={step}
					type="button"
					size="xs"
					variant={index === 0 ? "attention" : "outline"}
					wrap
					disabled={disabled || resuming}
					onClick={() => run(step)}
				>
					{label[step]}
				</Button>
			))}
			{!continuedIn && (
				<>
					<CopyFailureDetailsButton details={details} />
					<ViewFailureDetailsButton
						open={detailsOpen}
						onToggle={() => setDetailsOpen(!detailsOpen)}
					/>
				</>
			)}
		</div>
	);
	return (
		<>
			<ChatAlert
				tone={continuedIn ? "neutral" : "warn"}
				surface="strip"
				role="status"
				className="last:border-b-0 last:pb-0.5"
			>
				{/* The change's sentence keeps the strip's width, and the controls sit
				    beside the words under it while both fit, and under them
				    otherwise: a sign-in names an account and a computer, which can
				    take a narrow pane's whole width. With no words under it, they
				    sit beside the sentence. */}
				{said.length > 0 ? (
					<div className="min-w-0">
						{title}
						<div className="mt-0.5 flex flex-wrap items-center gap-x-3 gap-y-2.5">
							{/* The width the words need is in the strip's own size, as
							    beside the sentence: the words are set smaller. */}
							<div className="min-w-0 flex-[1_1_14em]">
								<span className="block text-[0.85em] text-muted-foreground">
									{said.join(" ")}
								</span>
							</div>
							{actions}
						</div>
					</div>
				) : (
					<div className="flex flex-wrap items-center gap-x-3 gap-y-2.5">
						<div className="min-w-0 flex-[1_1_14em]">{title}</div>
						{actions}
					</div>
				)}
			</ChatAlert>
			{/* Below the strip, so opening it moves none of the strip's controls. */}
			{detailsOpen && !continuedIn && (
				<div className="border-b border-glass-hairline px-1 pt-1 pb-1.5">
					<FailureDetailsPanel details={details} />
				</div>
			)}
		</>
	);
}
