import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import {
	closeAgentProviderMoveQuestion,
	moveAgentToProvider,
	useAgentProviderMoveQuestion,
} from "@/lib/agents/agentProviderMoveRequest";
import { t } from "@/lib/i18n";
import { PROVIDERS } from "@/types";

/** Asks before a move to another provider stops the agent's work (#2857). */
export function AgentProviderMoveDialogHost() {
	const question = useAgentProviderMoveQuestion((state) => state.question);
	if (!question) return null;
	const { move, revision } = question;
	const provider = PROVIDERS[move.provider].label;
	return (
		<Dialog open onOpenChange={(open) => !open && closeAgentProviderMoveQuestion()}>
			<DialogContent className="sm:max-w-md">
				<DialogHeader>
					<DialogTitle>{t("agents.move.stopAndGoOn", { provider })}</DialogTitle>
					<DialogDescription>{t("agents.runtime.discardSourceDescription")}</DialogDescription>
				</DialogHeader>
				<DialogActionFooter
					onCancel={closeAgentProviderMoveQuestion}
					confirmLabel={t("agents.move.stopAndGoOnAction", { provider })}
					variant="destructive"
					onConfirm={() => {
						closeAgentProviderMoveQuestion();
						void moveAgentToProvider(move, revision);
					}}
				/>
			</DialogContent>
		</Dialog>
	);
}
