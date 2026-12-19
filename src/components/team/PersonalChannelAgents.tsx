import { useId, useMemo, useState } from "react";
import { PersonalAgentChoices } from "@/components/team/PersonalAgentChoices";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { useChannelsSelection } from "@/components/team/useChannelsSelection";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { t } from "@/lib/i18n";
import { unmoved } from "@/lib/team/channelsViewStore";
import { chosenAtFirst, type LocalAgent, localAgents, offeredInOrder } from "@/lib/team/personalAgents";
import type { ConversationKey, TeamNotice } from "@/lib/team/teamModel";
import { settle } from "@/lib/team/teamNotices";
import { useStore } from "@/store";

/** This computer's agents as offered, but those in `except`, by their ids
 * there. */
function useOfferedAgents(except?: ReadonlySet<string>): LocalAgent[] {
	const agents = useStore((state) => state.agents);
	const projects = useStore((state) => state.projects);
	const agentActivity = useStore((state) => state.agentActivity);
	return useMemo(
		() =>
			offeredInOrder(localAgents({ agents, projects, agentActivity }).filter((agent) => !except?.has(agent.id))),
		[agents, projects, agentActivity, except],
	);
}

/** Which of `offered` are chosen: as offered at first until the person
 * chose, then as they chose. */
function useChosen(offered: readonly LocalAgent[], atFirst: (agents: readonly LocalAgent[]) => Set<string>) {
	const [chose, setChose] = useState<Set<string>>();
	const chosen = chose ?? atFirst(offered);
	const toggle = (agent: string) => {
		const next = new Set(chosen);
		if (!next.delete(agent)) next.add(agent);
		setChose(next);
	};
	const picked = offered.filter((agent) => chosen.has(agent.id)).map((agent) => agent.id);
	return { chosen, toggle, picked };
}

/** The personal workspace's first page (#2651), where its person comes
 * before it has a channel: a channel and the agents in it, made in one
 * step. The leads that run now come first and are chosen already. */
export function PersonalChannelStart({ organization }: { organization: string }) {
	const { actions } = useTeamChannels();
	const { select, openPanel } = useChannelsSelection();
	const offered = useOfferedAgents();
	const { chosen, toggle, picked } = useChosen(offered, chosenAtFirst);
	const [name, setName] = useState("");
	const [clientId] = useState(() => crypto.randomUUID());
	const [busy, setBusy] = useState(false);
	const [notice, setNotice] = useState<TeamNotice>();
	const title = useId();
	const create = async () => {
		const trimmed = name.trim();
		if (!trimmed || busy) return;
		setBusy(true);
		setNotice(undefined);
		const here = unmoved();
		const made = await settle(() =>
			actions.createChannel(organization, { name: trimmed, visibility: "open", clientId }),
		);
		if (!made.taken) {
			setBusy(false);
			return setNotice(made.notice);
		}
		const { addAgents } = actions;
		const added =
			picked.length === 0 || addAgents === undefined
				? { taken: true as const }
				: await settle(() => addAgents(made.conversation, picked));
		setBusy(false);
		if (!here()) return;
		select(made.conversation);
		// The channel is there: its members show who came in, and offer
		// again those who didn't.
		if (!added.taken) openPanel({ kind: "members", conversation: made.conversation });
	};
	return (
		<div className="flex min-h-0 min-w-0 flex-1 items-center justify-center overflow-y-auto p-6">
			<form
				aria-labelledby={title}
				className="flex w-full max-w-80 flex-col gap-4"
				onSubmit={(event) => {
					event.preventDefault();
					void create();
				}}
			>
				<div className="flex flex-col gap-1">
					<h2 id={title} className="m-0 text-sm font-medium text-foreground">
						{t("team.personal.start.title")}
					</h2>
					<p className="m-0 text-meta text-muted-foreground">{t("team.personal.start.description")}</p>
				</div>
				<Input
					autoFocus
					value={name}
					maxLength={80}
					readOnly={busy}
					aria-label={t("team.sidebar.channelName")}
					placeholder={t("team.sidebar.channelNamePlaceholder")}
					className="h-7 text-xs"
					onChange={(event) => {
						setName(event.target.value);
						setNotice(undefined);
					}}
				/>
				<PersonalAgentChoices agents={offered} chosen={chosen} disabled={busy} onToggle={toggle} />
				{notice && <TeamInlineNotice notice={notice} />}
				<Button type="submit" size="sm" disabled={busy || name.trim() === ""}>
					{t("team.sidebar.createChannel")}
				</Button>
			</form>
		</div>
	);
}

/** A channel's "Add agents" in the personal workspace: this computer's
 * agents that aren't in it yet, none chosen at first. */
export function PersonalAddAgents({
	conversation,
	present,
}: {
	conversation: ConversationKey;
	/** The agents in the channel, by their ids on this computer. */
	present: ReadonlySet<string>;
}) {
	const { actions } = useTeamChannels();
	const offered = useOfferedAgents(present);
	const [open, setOpen] = useState(false);
	const { chosen, toggle, picked } = useChosen(offered, () => new Set());
	const [busy, setBusy] = useState(false);
	const [notice, setNotice] = useState<TeamNotice>();
	const { addAgents } = actions;
	if (addAgents === undefined) return null;
	if (!open)
		return (
			<div className="px-3 pt-1 pb-3">
				<Button type="button" size="xs" variant="outline" onClick={() => setOpen(true)}>
					{t("team.personal.addAgents")}
				</Button>
			</div>
		);
	const add = async () => {
		if (picked.length === 0 || busy) return;
		setBusy(true);
		setNotice(undefined);
		const outcome = await settle(() => addAgents(conversation, picked));
		setBusy(false);
		if (!outcome.taken) return setNotice(outcome.notice);
		setOpen(false);
	};
	return (
		<form
			className="flex flex-col gap-2 px-3 pt-1 pb-3"
			onSubmit={(event) => {
				event.preventDefault();
				void add();
			}}
		>
			<PersonalAgentChoices agents={offered} chosen={chosen} disabled={busy} onToggle={toggle} />
			{notice && <TeamInlineNotice notice={notice} />}
			<div className="flex justify-end gap-2">
				<Button type="button" size="xs" variant="glass" disabled={busy} onClick={() => setOpen(false)}>
					{t("common.cancel")}
				</Button>
				<Button type="submit" size="xs" disabled={busy || picked.length === 0}>
					{t("team.personal.add")}
				</Button>
			</div>
		</form>
	);
}
