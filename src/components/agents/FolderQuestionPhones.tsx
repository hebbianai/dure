import { useEffect } from "react";
import { FOLDER_NOTE_MS, followTrust } from "@/components/agents/FolderQuestionCard";
import { useNameFolderQuestions } from "@/components/agents/useFolderQuestionNames";
import { folderTrustNames, trustedOutcome } from "@/lib/agents/folderQuestions";
import { t } from "@/lib/i18n";
import { type FolderQuestion, onFolderTrustedOnPhone } from "@/lib/ipc/dureFolderQuestions";
import { showToast } from "@/lib/toast";
import { visiblePath } from "@/lib/ui/visibleText";

/** The person's own paired phones and the questions: tells the app what the
 *  person calls each one's account and Agents, and follows a phone's Trust as
 *  the card follows its own, saying also what started. It draws nothing; the main window mounts it beside
 *  the corner card, so what changes here renders nothing else. */
export function FolderQuestionPhones({ waiting }: { waiting: readonly FolderQuestion[] }) {
	useNameFolderQuestions(waiting);
	useEffect(() => {
		const listening = onFolderTrustedOnPhone(({ agentName: agent, phone, receipts, moves, ...asked }) => {
			const folder = visiblePath(asked.folder);
			const outcome = trustedOutcome(receipts);
			const { provider } = folderTrustNames({ provider: asked.provider, account: null }, []);
			followTrust(outcome, { provider, folder, agent, moves, profile: asked.server });
			if (outcome.kind === "started")
				showToast(
					moves
						? t("agents.folderTrust.movedFromPhone", { agent, provider, folder, phone })
						: t("agents.folderTrust.startedFromPhone", { agent, folder, phone }),
					{ ms: FOLDER_NOTE_MS, path: folder },
				);
		}).catch((error) => console.error("[folder trust]", error));
		return () => {
			void listening.then((stop) => stop?.());
		};
	}, []);
	return null;
}
