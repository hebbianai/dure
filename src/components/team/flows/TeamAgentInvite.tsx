import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { useFlowRequest, useTeamFlows } from "@/components/team/flows/TeamFlowsContext";
import { DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { t } from "@/lib/i18n";
import { rememberAgentChannel } from "@/lib/team/agentChannels";
import { useTeamFlowsView } from "@/lib/team/flows/flowsViewStore";
import { agentInviteTarget } from "@/lib/team/flows/workspaceFlows";
import type { ConversationKey, OrganizationId } from "@/lib/team/teamModel";

/** Finish the owner's Create request once the new workspace is listed.
 * Making the link is a separate choice, after checking the channel. */
export function TeamAgentInvite({ organization, agentId, agentName, onMade }: {
	organization: OrganizationId;
	agentId: string;
	agentName: string;
	onMade(link: string, expiresAtMs: number): void;
}) {
	const { snapshot, actions } = useTeamFlows();
	const channels = useTeamChannels();
	const close = useTeamFlowsView((view) => view.close);
	const { busy, notice, run } = useFlowRequest({ holds: true });
	const [clientId] = useState(() => crypto.randomUUID());
	const [key, setKey] = useState<ConversationKey>();
	const { ready, target } = agentInviteTarget(snapshot, channels.snapshot, organization, key, agentName);
	const workspaceName = snapshot.workspaces.find((entry) => entry.id === organization)?.name;
	const { createChannel, show } = channels.actions;
	const create = useCallback(() => run(
		() => createChannel(organization, { name: agentName, visibility: "private", clientId }),
		({ conversation }) => setKey(conversation),
	), [agentName, clientId, createChannel, organization, run]);
	const started = useRef(false);
	useEffect(() => {
		if (!ready || started.current) return;
		started.current = true;
		void create();
	}, [ready, create]);
	// A new conversation's grants are read when it is shown.
	useEffect(() => key && show(key), [key, show]);
	const current = useRef(target);
	useLayoutEffect(() => {
		current.current = target;
		return () => { current.current = undefined; };
	}, [target]);
	const make = () => {
		if (!target) return;
		void run(async () => {
			if (!await rememberAgentChannel({ agentId, agentName, organization, conversation: target }))
				return { taken: false, notice: { reason: "hosting.storage" } };
			if (current.current !== target)
				return { taken: false, notice: { reason: "denied" } };
			return actions.invite(organization, { role: "member", conversations: [target] });
		}, ({ link, expiresAtMs }) => onMade(link, expiresAtMs));
	};
	const retry = !key && !!notice;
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
			{!target && !retry && !busy && (
				<p role="status" className="m-0 text-meta text-muted-foreground">
					{t("team.flows.inviteAgent.checking")}
				</p>
			)}
			<DialogActionFooter
				onCancel={close}
				confirmLabel={retry ? t("common.retry") : t("team.flows.invite.make")}
				busyLabel={t("team.flows.confirming")}
				busy={busy}
				disabled={retry ? !ready : !target}
				onConfirm={retry ? create : make}
			/>
		</>
	);
}
