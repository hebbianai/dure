import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { usePaneAgentUpdate } from "@/components/agents/useAgentUpdate";
import { Button } from "@/components/ui/button";
import { usePaneActionPending } from "@/components/workspace/useNamedPaneAction";
import {
	buildNativeAgentRehostPresentation,
	type NativeAgentRehostPresentationV1,
	type NativeAgentRehostSurface,
} from "@/lib/agents/agentRehostSurface";
import { agentUpdateBackend } from "@/lib/agents/agentUpdateBackend";
import { addAgentUpdate } from "@/lib/agents/agentUpdateRun";
import { t } from "@/lib/i18n";

type NativeAgentRehostNoticeProps =
	| {
			/** Names the message, so the input it heads is described by it. */
			id: string;
			message: string;
			agentId: string;
			/** The pane that presents the agent: its Refresh in progress. */
			paneId: string;
			surface?: undefined;
	  }
	| {
			/** Names the message, so the input it heads is described by it. */
			id: string;
			message: string;
			/** Mirrored rehost state and update command from the source pane. */
			surface: NativeAgentRehostSurface;
			agentId?: undefined;
			paneId?: undefined;
	  };

function RehostNoticeAlert({
	id,
	message,
	presentation,
	onUpdate,
}: {
	id: string;
	message: string;
	presentation: NativeAgentRehostPresentationV1;
	onUpdate: () => void;
}) {
	const { refreshing, offerVersion, rowText, refused } = presentation;
	return (
		<ChatAlert
			tone={refused ? "destructive" : "neutral"}
			surface="strip"
			role={refused ? "alert" : "status"}
			action={
				offerVersion && (
					<Button
						type="button"
						size="xs"
						variant="attention"
						disabled={refreshing}
						onClick={onUpdate}
					>
						{t("agents.update.paneAction", { version: offerVersion })}
					</Button>
				)
			}
		>
			<span id={id} data-selectable className="block">
				{message}
			</span>
			<span data-selectable className="block text-muted-foreground">
				{rowText ??
					t(
						offerVersion
							? "agents.update.betweenTurns"
							: "agents.update.refreshNow",
					)}
			</span>
		</ChatAlert>
	);
}

function LocalPaneRehostNotice({
	id,
	message,
	agentId,
	paneId,
}: {
	id: string;
	message: string;
	agentId: string;
	paneId: string;
}) {
	const refreshing = usePaneActionPending(paneId, "rehost");
	const { offer, held, refused, stoppedAt } = usePaneAgentUpdate(agentId);
	const presentation = buildNativeAgentRehostPresentation({
		refreshing,
		offer,
		held,
		refused,
		stoppedAt,
	});
	return (
		<RehostNoticeAlert
			id={id}
			message={message}
			presentation={presentation}
			onUpdate={() => {
				if (offer) addAgentUpdate(offer, agentUpdateBackend);
			}}
		/>
	);
}

/** The strip that heads the composer while only a newer Host would open
 * Send: why, and the way there. An agent on an older Dure gets "Update to
 * <release>", which hands it to the Update agents run: the run restarts it
 * between turns. While the run has it in hand the strip says what that row
 * says, with no button, and one the run could not ask says why beside the
 * button. Otherwise it names Refresh, which restarts the agent now. In a
 * large window, `surface` mirrors the same strip and routes Update back to
 * the source pane's window. */
export function NativeAgentRehostNotice(props: NativeAgentRehostNoticeProps) {
	if (props.surface) {
		const { id, message, surface } = props;
		return (
			<RehostNoticeAlert
				id={id}
				message={message}
				presentation={surface.presentation}
				onUpdate={() => void surface.run({ kind: "update" })}
			/>
		);
	}
	return (
		<LocalPaneRehostNotice
			id={props.id}
			message={props.message}
			agentId={props.agentId}
			paneId={props.paneId}
		/>
	);
}
