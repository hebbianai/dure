import { useNameFolderQuestions } from "@/components/agents/useFolderQuestionNames";
import type { FolderQuestion } from "@/lib/ipc/dureFolderQuestions";

/** Tells the app what the person calls each question's account and Agents, for
 *  their own paired phones. It draws nothing; the main window mounts it beside
 *  the corner card, so what changes here renders nothing else. */
export function FolderQuestionPhones({ waiting }: { waiting: readonly FolderQuestion[] }) {
	useNameFolderQuestions(waiting);
	return null;
}
