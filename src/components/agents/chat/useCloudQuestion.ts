import { useEffect, useMemo, useRef, useState } from "react";
import type { ChatCloudQuestion } from "@/components/agents/chat/ChatCloudBranch";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import { canAnswerCloudQuestion, openCloudQuestion } from "@/lib/agents/chat/cloudQuestion";
import { t } from "@/lib/i18n";
import { BACKEND_FEATURES, backendSupports } from "@/lib/ipc";
import { allowCloudPush } from "@/lib/ipc/dureCloudPush";
import { errorMessage } from "@/lib/payloadGuards";
import { showErrorToast } from "@/lib/toast";
import { isMainWindow } from "@/lib/workspace/window/windows";

/** The question that the newest turn's changes in the cloud put to the person,
 * with its answers; null while there is none. `closed`: the surface takes no
 * message now. */
export function useCloudQuestion(
	session: AgentChatSessionView,
	closed: boolean,
): ChatCloudQuestion | null {
	const open = openCloudQuestion(session);
	const itemId = open?.itemId;
	const branch = open?.waiting.branch;
	const repository = open?.waiting.repository;
	// The yes is kept on this computer, where only the main window writes it.
	const here = session.draftIdentity.backendProfileId === "local" && isMainWindow();
	const lasting = here ? repository : undefined;
	const [keeps, setKeeps] = useState(false);
	useEffect(() => {
		if (!lasting) return;
		let current = true;
		void backendSupports(BACKEND_FEATURES.cloudPushAllowed).then(
			(supported) => current && setKeeps(supported),
			() => {},
		);
		return () => {
			current = false;
		};
	}, [lasting]);
	const [saving, setSaving] = useState(false);
	const answerRef = useRef(session.answerCloudQuestion);
	answerRef.current = session.answerCloudQuestion;
	const disabled = saving || !canAnswerCloudQuestion(session, closed);
	return useMemo(() => {
		if (itemId === undefined || branch === undefined) return null;
		// The session says why a send did not go, above the composer.
		const answer = (message?: string) => void answerRef.current(message).catch(() => {});
		return {
			itemId,
			disabled,
			bring: () => answer(t("agents.chat.cloudQuestion.message", { branch })),
			always:
				keeps && lasting
					? async () => {
							setSaving(true);
							try {
								await allowCloudPush(lasting);
							} catch (error) {
								showErrorToast(
									t("agents.chat.cloudQuestion.failed", { error: errorMessage(error) }),
								);
								return;
							} finally {
								setSaving(false);
							}
							answer(t("agents.chat.cloudQuestion.messageAlways", { branch }));
						}
					: undefined,
			notNow: () => answer(),
		};
	}, [itemId, branch, disabled, keeps, lasting]);
}
