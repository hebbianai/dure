import { type ReactNode, useMemo, useState } from "react";
import { AgentCredentialSwitcher } from "@/components/agents/AgentCredentialSwitcher";
import { AgentRenameDialog } from "@/components/agents/AgentRenameDialog";
import { useAgentAccountSwitch } from "@/components/agents/useAgentAccountSwitch";
import { useAgentRelations } from "@/components/agents/useAgentRelations";
import {
	useAgentAccountName,
	useAgentRowTitles,
	useAgentServerName,
} from "@/components/agents/useAgentRowFacts";
import { useOlderAgents } from "@/components/agents/useAgentUpdate";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { agentManagerBackendProfileId } from "@/lib/agents/agentChangeWatch";
import { agentCredentialPort } from "@/lib/agents/agentCredentialPort";
import { openAgentUpdate } from "@/lib/agents/agentUpdateRun";
import { revealAgent } from "@/lib/agents/nextUpNavigation";
import { t } from "@/lib/i18n";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { isHmuxPaneBinding } from "@/lib/terminal/terminalBinding";
import { isMainWindow } from "@/lib/workspace/window/windows";
import { useStore } from "@/store";
import { type Agent, PROVIDERS } from "@/types";

/** The About tab of a conversation's right side (#2651): what Dure knows of
 * the agent, then what the person can do with it. The conversation's head
 * names it and nothing else, so its account, its name and the way to its
 * Space are here. A fact Dure doesn't know has no row. */
export function WorkSideAbout({ agent }: { agent: Agent }) {
	const [renaming, setRenaming] = useState(false);
	const runsOn = useRunsOn(agent);
	const worksFor = useWorksFor(agent.id);
	// "Update agents" runs in the main window, and opens its list there.
	const older = useOlderAgents();
	const updatable = isMainWindow() && older.some((entry) => entry.agentId === agent.id);
	return (
		<ScrollArea className="min-h-0 flex-1">
			<div data-slot="work-side-about" className="flex flex-col gap-5 px-5 py-4">
				<dl className="m-0 flex flex-col text-xs">
					<Fact label={t("work.side.about.agent")}>{PROVIDERS[agent.provider].label}</Fact>
					<Fact label={t("work.side.about.account")}>
						<Account agent={agent} />
					</Fact>
					<div aria-hidden="true" className="my-2.5 h-px bg-glass-hairline" />
					<Fact label={t("work.side.about.runsOn")}>{runsOn}</Fact>
					{agent.branch && <Fact label={t("spaces.pane.branch")}>{agent.branch}</Fact>}
					{worksFor && <Fact label={t("work.side.about.worksFor")}>{worksFor}</Fact>}
				</dl>
				<div className="flex flex-wrap gap-2">
					<Button type="button" variant="outline" size="sm" onClick={() => setRenaming(true)}>
						{t("common.agentRename.tooltip")}
					</Button>
					<Button type="button" variant="outline" size="sm" onClick={() => revealAgent(agent.id)}>
						{t("work.detail.showInSpace")}
					</Button>
					{updatable && (
						<Button type="button" variant="outline" size="sm" onClick={openAgentUpdate}>
							{t("agents.update.open")}
						</Button>
					)}
				</div>
			</div>
			<AgentRenameDialog agent={agent} open={renaming} onOpenChange={setRenaming} />
		</ScrollArea>
	);
}

/** One fact: its name, and what it is at the row's end. A long one, such as
 * a branch, wraps whole and is never cut. */
function Fact({ label, children }: { label: string; children: ReactNode }) {
	return (
		<div className="flex min-h-8 items-center justify-between gap-6 py-1">
			<dt className="shrink-0 text-muted-foreground">{label}</dt>
			<dd className="m-0 flex min-w-0 justify-end text-right text-foreground [overflow-wrap:anywhere]">
				{children}
			</dd>
		</div>
	);
}

/** This computer, or the server the agent runs on by its name. */
function useRunsOn(agent: Agent): string {
	const server = useAgentServerName(agent.id);
	const onServer = useStore((state) => {
		const backend = agentManagerBackendProfileId(agent);
		return (
			state.projects.find((project) => project.id === agent.projectId)?.sshHostId !== undefined ||
			(backend !== undefined && backend !== LOCAL_BACKEND_PROFILE)
		);
	});
	return onServer && server ? server : t("common.backend.thisComputer");
}

/** The agent that manages this one, by the title its rows show. */
function useWorksFor(agentId: string): string | undefined {
	const manager = useAgentRelations().managerOf(agentId);
	const keys = useMemo(() => (manager === undefined ? [] : [manager]), [manager]);
	return useAgentRowTitles(keys)[0];
}

/** The account the agent runs on, with the control that moves it to another
 * where the provider has accounts. An SSH agent signs in on its host from a
 * terminal in its pane's dock, which this side has none of: its account is
 * plain words here, and its pane's toolbar offers the switch. */
function Account({ agent }: { agent: Agent }) {
	const signsInOnItsHost = isHmuxPaneBinding(agent.runtimeBinding) && agent.runtimeBinding.source === "ssh";
	return signsInOnItsHost ? <AccountName agent={agent} /> : <AccountSwitch agent={agent} />;
}

function AccountName({ agent }: { agent: Agent }) {
	return useAgentAccountName(agent) ?? t("common.default");
}

function AccountSwitch({ agent }: { agent: Agent }) {
	const [transitioning, setTransitioning] = useState(false);
	const [menuOpen, setMenuOpen] = useState(false);
	const port = useMemo(
		() => ({
			...agentCredentialPort(agent.id),
			menu: { open: menuOpen, onOpenChange: setMenuOpen },
		}),
		[agent.id, menuOpen],
	);
	const account = useAgentAccountSwitch({
		agent,
		binding: isHmuxPaneBinding(agent.runtimeBinding) ? agent.runtimeBinding : undefined,
		port,
		transitioning,
		setTransitioning,
	});
	if (!account.switcher) return <AccountName agent={agent} />;
	return (
		<>
			<AgentCredentialSwitcher {...account.switcher} />
			{account.dialog}
		</>
	);
}
