import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { useServerName } from "@/components/agents/useFolderQuestionNames";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import { KeepWhole } from "@/components/common/KeepWhole";
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import {
	closeAgentProviderMoveQuestion,
	moveAgentToProvider,
	providerMovePlace,
	useAgentProviderMoveQuestion,
} from "@/lib/agents/agentProviderMoveRequest";
import { t } from "@/lib/i18n";
import { PROVIDERS } from "@/types";

/** Asks before a move to another provider stops the agent's work (#2857) or
 * takes it to a login outside its project's accounts (#4643). */
export function AgentProviderMoveDialogHost() {
	const question = useAgentProviderMoveQuestion((state) => state.question);
	const { agent, project, profileId } = providerMovePlace(question?.move.agentId ?? "");
	const server = useServerName(profileId === "local" ? undefined : profileId) ?? profileId;
	if (!question) return null;
	const { move, asks, agrees } = question;
	const provider = PROVIDERS[move.provider].label;
	const account = move.accountName;
	const words = {
		stop: {
			title: t("agents.move.stopAndGoOn", { provider }),
			body: t("agents.runtime.discardSourceDescription"),
			confirm: t("agents.move.stopAndGoOnAction", { provider }),
		},
		outsideProject: {
			title: t("agents.chat.recovery.goOnWith", { provider }),
			body: t(agrees.keptFor ? "settings.accountKeep.move" : "agents.projectAccounts.switchConfirm", {
				projects: agrees.keptFor ?? "",
				account,
				project: project?.name ?? agent?.projectId ?? "",
				agent: agent ? agentDisplayName(agent) : move.agentId,
			}),
			confirm: t("agents.projectAccounts.goOnWithButton", { provider, account }),
		},
		otherApp: {
			title: t("agents.chat.recovery.goOnWith", { provider }),
			body: t("settings.projectAccounts.otherApp", { server }),
			confirm: t("agents.projectAccounts.replaceAndGoOn"),
		},
	}[asks];
	return (
		<Dialog open onOpenChange={(open) => !open && closeAgentProviderMoveQuestion()}>
			<DialogContent className="sm:max-w-md">
				<DialogHeader>
					<DialogTitle>{words.title}</DialogTitle>
					<DialogDescription>
						<KeepWhole text={words.body} name={asks === "otherApp" ? server : undefined} />
					</DialogDescription>
				</DialogHeader>
				<DialogActionFooter
					onCancel={closeAgentProviderMoveQuestion}
					confirmLabel={words.confirm}
					wholeLabel
					variant={asks === "stop" ? "destructive" : "default"}
					onConfirm={() => {
						closeAgentProviderMoveQuestion();
						void moveAgentToProvider(move, agrees);
					}}
				/>
			</DialogContent>
		</Dialog>
	);
}
