import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogFooter,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { useServerName } from "@/components/agents/useFolderQuestionNames";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import { KeepWhole } from "@/components/common/KeepWhole";
import { ConfirmationButton } from "@/components/ui/button";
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
	const { move, asks, agrees, mayWait } = question;
	const go = (agreed: typeof agrees) => {
		closeAgentProviderMoveQuestion();
		void moveAgentToProvider(move, agreed);
	};
	const provider = PROVIDERS[move.provider].label;
	const account = move.accountName;
	const agentName = agent ? agentDisplayName(agent) : move.agentId;
	const words = {
		stop: {
			title: t("agents.move.ask", { provider }),
			body: t("agents.move.stopNowDiscards", { agent: agentName }),
			confirm: t("agents.move.stopNow"),
		},
		outsideProject: {
			title: t("agents.chat.recovery.goOnWith", { provider }),
			body: t(agrees.keptFor ? "settings.accountKeep.move" : "agents.projectAccounts.switchConfirm", {
				projects: agrees.keptFor ?? "",
				account,
				project: project?.name ?? agent?.projectId ?? "",
				agent: agentName,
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
						<KeepWhole text={words.body} name={asks === "otherApp" ? server : asks === "stop" ? agentName : undefined} />
					</DialogDescription>
				</DialogHeader>
				{asks === "stop" && mayWait ? (
					<DialogFooter className="sm:flex-wrap">
						<ConfirmationButton variant="glass" onClick={closeAgentProviderMoveQuestion}>
							{t("common.cancel")}
						</ConfirmationButton>
						<ConfirmationButton variant="destructive" onClick={() => go(agrees)}>
							{words.confirm}
						</ConfirmationButton>
						<ConfirmationButton onClick={() => go({ whenIdle: true })}>
							{t("agents.move.whenIdle")}
						</ConfirmationButton>
					</DialogFooter>
				) : (
					<DialogActionFooter
						onCancel={closeAgentProviderMoveQuestion}
						confirmLabel={words.confirm}
						wholeLabel
						variant={asks === "stop" ? "destructive" : "default"}
						onConfirm={() => go(agrees)}
					/>
				)}
			</DialogContent>
		</Dialog>
	);
}
