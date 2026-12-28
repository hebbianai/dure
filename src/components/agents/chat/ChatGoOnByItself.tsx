import { createContext, useContext, useState } from "react";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { inRecoveryGroup } from "@/lib/agents/accountRecoveryContract";
import { useBackendLoginNames } from "@/lib/agents/backendLoginRegistry";
import type {
	AgentAccountMoveNoticeV1,
	AgentInteractionBindingV1,
} from "@/lib/agents/chat/agentConversationTypes";
import { stoppedAtLimit } from "@/lib/agents/chat/turnFailureReason";
import { allowGoingOn } from "@/lib/agents/goOnByItself";
import { t } from "@/lib/i18n";
import { CHAT_QUIET_ACTION } from "@/lib/ui/chatQuietAction";
import { PROVIDERS } from "@/types";

/** The login the conversation runs on now, and the backend that has it. */
export const ChatLoginContext = createContext<
	| {
			readonly backendProfileId: string;
			readonly binding: AgentInteractionBindingV1;
	  }
	| undefined
>(undefined);

/** Under the line of a person's move to another provider at a limit: lets
 * Dure make the next one itself (#2857). One press, and the recovery settings
 * take it back. Nothing where the backend already does it, or can't. */
export function ChatGoOnByItself({
	notice,
}: {
	notice: AgentAccountMoveNoticeV1;
}) {
	const login = useContext(ChatLoginContext);
	const [press, setPress] = useState<"allowing" | "allowed" | "failed">();
	const profile = login?.binding.executionProfile;
	const generation =
		profile?.kind === "credential_reference"
			? profile.credential_generation
			: null;
	const from = notice.fromProvider;
	const offered =
		login !== undefined &&
		from !== undefined &&
		generation !== null &&
		stoppedAtLimit(notice.stoppedBy) &&
		login.binding.providerId === notice.provider;
	const allowed = useBackendLoginNames(
		offered ? login.backendProfileId : undefined,
		from,
	)?.goOnWith;
	const on = allowed?.some(
		(account) => account.profile.providerId === notice.provider,
	);
	// A group of its own provider keeps the login's agents there (#4643), so
	// allowing it would do nothing.
	const to = useBackendLoginNames(
		offered && on === false ? login.backendProfileId : undefined,
		notice.provider,
	);
	const provider = notice.provider && PROVIDERS[notice.provider].label;
	// Settings can turn it off again while this line shows.
	if (on && provider && press === "allowed") {
		return (
			<p className="pl-5" role="status">
				{t("agents.chat.notice.byItself.on", { provider })}
			</p>
		);
	}
	if (
		!offered ||
		!from ||
		!provider ||
		profile?.kind !== "credential_reference" ||
		on !== false ||
		!to ||
		inRecoveryGroup(to.policy?.groups, to.profiles, profile.reference_id)
	)
		return null;
	return (
		<div className="flex flex-wrap items-center gap-x-2 gap-y-1 pt-1 pl-5">
			<Button
				type="button"
				size="xs"
				variant="outline"
				wrap
				className={CHAT_QUIET_ACTION}
				disabled={press === "allowing"}
				onClick={() => {
					setPress("allowing");
					void allowGoingOn(login.backendProfileId, from, {
						schemaVersion: 1,
						providerId: login.binding.providerId,
						referenceId: profile.reference_id,
						credentialGeneration: generation,
					}).then(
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
