import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { useFlowRequest, useTeamFlows } from "@/components/team/flows/TeamFlowsContext";
import { DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { t } from "@/lib/i18n";
import { type AgentChannel, type PendingAgentChannel, rememberAgentChannel } from "@/lib/team/agentChannels";
import { useTeamFlowsView } from "@/lib/team/flows/flowsViewStore";
import { agentInviteTarget, HOLD_LIMIT_MS } from "@/lib/team/flows/workspaceFlows";
import { type ConversationKey, conversationKey } from "@/lib/team/teamModel";

/** Continue Create link as the workspace and then its grants arrive.
 * A failure stops here until the owner retries this step. */
export function TeamAgentInvite({ setup, onMade }: {
	setup: PendingAgentChannel | AgentChannel;
	onMade(link: string, expiresAtMs: number): void;
}) {
	const { organization, agentId, agentName } = setup;
	const { snapshot, actions } = useTeamFlows();
	const channels = useTeamChannels();
	const close = useTeamFlowsView((view) => view.close);
	const { busy, notice, run } = useFlowRequest({ holds: true });
	const [stored, setStored] = useState("conversation" in setup);
	const [key, setKey] = useState<ConversationKey | undefined>(() =>
		"conversation" in setup ? conversationKey(organization, setup.conversation) : undefined);
	const { ready, target } = agentInviteTarget(snapshot, channels.snapshot, organization, key, agentName);
	const workspaceName = snapshot.workspaces.find((entry) => entry.id === organization)?.name;
	const { createChannel, show } = channels.actions;
	// A new conversation's grants are read when it is shown.
	useEffect(() => key && show(key), [key, show]);
	const current = useRef(target);
	useLayoutEffect(() => {
		current.current = target;
		return () => { current.current = undefined; };
	}, [target]);
	const step = !stored ? "save" : !key && ready ? "channel" : target ? "invite" : undefined;
	const advance = useCallback(() => {
		if (step === "save") return run(async () => await rememberAgentChannel(setup)
			? { taken: true } : { taken: false, notice: { reason: "hosting.storage" } }, () => setStored(true));
		if (step === "channel" && "clientId" in setup) return run(
			() => createChannel(organization, { name: agentName, visibility: "private", clientId: setup.clientId }),
			({ conversation }) => setKey(conversation),
		);
		if (!target) return;
		void run(async () => {
			if (!await rememberAgentChannel({ agentId, agentName, organization, conversation: target }))
				return { taken: false, notice: { reason: "hosting.storage" } };
			if (current.current !== target)
				return { taken: false, notice: { reason: "denied" } };
			return actions.invite(organization, { role: "member", conversations: [target] });
		}, ({ link, expiresAtMs }) => onMade(link, expiresAtMs));
	}, [step, run, setup, createChannel, organization, agentName, target, agentId, actions, onMade]);
	const started = useRef<string>(undefined);
	useEffect(() => {
		if (!step || busy || notice || step === started.current) return;
		started.current = step;
		void advance();
	}, [step, busy, notice, advance]);
	const checking = !step && !notice && !busy;
	const [overdue, setOverdue] = useState(false);
	useEffect(() => {
		if (!checking) return;
		const timer = window.setTimeout(() => setOverdue(true), HOLD_LIMIT_MS);
		return () => window.clearTimeout(timer);
	}, [checking]);
	return (
		<>
			<DialogHeader>
				<DialogTitle className="wrap-anywhere">
					{t("team.flows.invite.title", { name: workspaceName ?? agentName })}
				</DialogTitle>
				<DialogDescription>
					{t("team.flows.invite.description")} {t("team.flows.inviteAgent.mac")}
				</DialogDescription>
			</DialogHeader>
			<p className="m-0 text-xs wrap-anywhere">
				{t("team.flows.inviteAgent.member", { agent: agentName })}
			</p>
			{notice && <TeamInlineNotice notice={notice} />}
			{checking && overdue && <TeamInlineNotice notice={{ reason: "unavailable" }} />}
			{checking && !overdue && (
				<p role="status" className="m-0 text-meta text-muted-foreground">
					{t("team.flows.inviteAgent.checking")}
				</p>
			)}
			{notice && <DialogActionFooter
				onCancel={close}
				confirmLabel={t("common.retry")}
				busy={busy}
				disabled={!step}
				onConfirm={advance}
			/>}
		</>
	);
}
