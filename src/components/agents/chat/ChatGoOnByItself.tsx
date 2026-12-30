import { createContext, useContext, useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { inRecoveryGroup } from "@/lib/agents/accountRecoveryContract";
import { useBackendLoginNames } from "@/lib/agents/backendLoginRegistry";
import type {
	AgentAccountMoveNoticeV1,
	AgentExecutionProfileV1,
	AgentInteractionBindingV1,
} from "@/lib/agents/chat/agentConversationTypes";
import { stoppedAtLimit } from "@/lib/agents/chat/turnFailureReason";
import type { TurnFailureReason } from "@/lib/agents/chat/turnFailureReason";
import { allowGoingOn, goesOnByItself, goesOnCapabilities, type GoOnList } from "@/lib/agents/goOnByItself";
import { backendDeclares } from "@/lib/agents/providerMove";
import { t } from "@/lib/i18n";
import { CHAT_QUIET_ACTION } from "@/lib/ui/chatQuietAction";
import { cn } from "@/lib/utils";
import { type Provider, PROVIDERS } from "@/types";

/** The login the conversation runs on now, and the backend that has it. */
export const ChatLoginContext = createContext<
	| {
			readonly backendProfileId: string;
			readonly binding: AgentInteractionBindingV1;
	  }
	| undefined
>(undefined);

/** Under the line of a move to another provider in a Chat. */
export function ChatGoOnByItself({
	notice,
}: {
	notice: AgentAccountMoveNoticeV1;
}) {
	const login = useContext(ChatLoginContext);
	const { provider, fromProvider } = notice;
	if (
		!login ||
		!provider ||
		!fromProvider ||
		login.binding.providerId !== provider
	)
		return null;
	return (
		<GoOnByItself
			list="goOnWith"
			backendProfileId={login.backendProfileId}
			from={fromProvider}
			to={provider}
			stoppedBy={notice.stoppedBy}
			executionProfile={login.binding.executionProfile}
			className="pl-5"
		/>
	);
}

const ALLOWED_TEXT = {
	goOnWith: "agents.chat.notice.byItself.on",
	terminalsGoOnWith: "agents.chat.notice.byItself.onTerminal",
} as const satisfies Record<GoOnList, string>;

/** Under the line of a person's move to another provider at a limit: lets
 * Dure make the next one of such agents itself (#2857). One press, and the
 * recovery settings take it back. Nothing where the backend already does it,
 * or can't. */
export function GoOnByItself({
	list,
	backendProfileId,
	from,
	to: target,
	stoppedBy,
	executionProfile,
	className,
}: {
	/** The Chats' or the terminals'. */
	list: GoOnList;
	backendProfileId: string;
	from: Provider;
	to: Provider;
	stoppedBy: TurnFailureReason | undefined;
	/** The login it runs on now. */
	executionProfile: AgentExecutionProfileV1;
	className?: string;
}) {
	const [press, setPress] = useState<"allowing" | "allowed" | "failed">();
	const generation =
		executionProfile.kind === "credential_reference"
			? executionProfile.credential_generation
			: null;
	const fits =
		generation !== null && stoppedAtLimit(stoppedBy) && goesOnByItself(from);
	const [declaredBy, setDeclaredBy] = useState<string>();
	useEffect(() => {
		if (!fits) return;
		let shown = true;
		void backendDeclares(backendProfileId, goesOnCapabilities(target, list)).then((declares) => {
			if (shown && declares) setDeclaredBy(backendProfileId);
		});
		return () => {
			shown = false;
		};
	}, [fits, backendProfileId, target, list]);
	const offered = fits && declaredBy === backendProfileId;
	const allowed = useBackendLoginNames(
		offered ? backendProfileId : undefined,
		from,
	)?.[list];
	const on = allowed?.some((account) => account.profile.providerId === target);
	// A group of its own provider keeps the login's agents there (#4643), so
	// allowing it would do nothing.
	const to = useBackendLoginNames(
		offered && on === false ? backendProfileId : undefined,
		target,
	);
	const provider = PROVIDERS[target].label;
	// Settings can turn it off again while this line shows.
	if (on && press === "allowed") {
		return (
			<p className={className} role="status">
				{t(ALLOWED_TEXT[list], { provider })}
			</p>
		);
	}
	if (
		!offered ||
		executionProfile.kind !== "credential_reference" ||
		on !== false ||
		!to ||
		inRecoveryGroup(
			to.policy?.groups,
			to.profiles,
			executionProfile.reference_id,
		)
	)
		return null;
	return (
		<div
			className={cn(
				"flex flex-wrap items-center gap-x-2 gap-y-1 pt-1",
				className,
			)}
		>
			<Button
				type="button"
				size="xs"
				variant="outline"
				wrap
				className={CHAT_QUIET_ACTION}
				disabled={press === "allowing"}
				onClick={() => {
					setPress("allowing");
					void allowGoingOn(
						backendProfileId,
						from,
						{
							schemaVersion: 1,
							providerId: target,
							referenceId: executionProfile.reference_id,
							credentialGeneration: generation,
						},
						list,
					).then(
						() => setPress("allowed"),
						() => setPress("failed"),
					);
				}}
			>
				{t("agents.chat.notice.byItself.allow", { provider })}
			</Button>
			{press === "failed" && (
				<ErrorText className="text-[1em]">
					{t("agents.chat.notice.byItself.failed")}
				</ErrorText>
			)}
		</div>
	);
}
