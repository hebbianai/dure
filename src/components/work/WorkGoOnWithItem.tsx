import { AccountRowLabel, useAccountRowLimit } from "@/components/agents/AccountRowLabel";
import { useProviderMoveLogins } from "@/components/agents/chat/useProviderMove";
import { ProviderGlyph } from "@/components/agents/ProviderLogo";
import { useAgentAccountChoices } from "@/components/agents/useAgentAccountChoices";
import {
	ContextMenuItem,
	ContextMenuLabel,
	ContextMenuSub,
	ContextMenuSubContent,
	ContextMenuSubTrigger,
} from "@/components/ui/context-menu";
import {
	DropdownMenuItem,
	DropdownMenuLabel,
	DropdownMenuSub,
	DropdownMenuSubContent,
	DropdownMenuSubTrigger,
} from "@/components/ui/dropdown-menu";
import { useWorkLaunchSelection } from "@/components/work/useWorkLaunchSelection";
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import { moveAgentToProvider } from "@/lib/agents/agentProviderMoveRequest";
import { agentChangeWaits } from "@/lib/agents/agentRuntimeAtRest";
import { t } from "@/lib/i18n";
import { type Agent, PROVIDERS } from "@/types";

/** "Go on with …" in a Work menu (#2857): the same agent, in the same
 * conversation, on a login of another provider. Only for a Chat whose backend
 * starts no turn by the move; a terminal can't be told yet what was said. */
export function WorkGoOnWithItem({ agent, dropdown }: { agent: Agent; dropdown: boolean }) {
	return agent.interactionProfile?.kind === "structured_protocol" ? (
		<ChatGoOnWithItem agent={agent} dropdown={dropdown} />
	) : null;
}

function ChatGoOnWithItem({ agent, dropdown }: { agent: Agent; dropdown: boolean }) {
	const { launch, project, accounts, busy } = useWorkLaunchSelection(agent);
	const own = useAgentAccountChoices(agent, { accounts, project }, true);
	const { provider, pool } = useProviderMoveLogins(agent, {
		accounts,
		project,
		own,
		currentCredentialId: own.current(agentCredentialReferenceId(agent))?.id,
		permissionMode: launch?.loaded ? launch.permissionMode : undefined,
		atRest: true,
	});
	const localUsage = !own.backend;
	const limitOf = useAccountRowLimit(provider ?? agent.provider, { open: provider !== undefined, localUsage });
	if (!provider || pool.length === 0) return null;
	const Sub = dropdown ? DropdownMenuSub : ContextMenuSub;
	const Trigger = dropdown ? DropdownMenuSubTrigger : ContextMenuSubTrigger;
	const Content = dropdown ? DropdownMenuSubContent : ContextMenuSubContent;
	const Label = dropdown ? DropdownMenuLabel : ContextMenuLabel;
	const Item = dropdown ? DropdownMenuItem : ContextMenuItem;
	const { label } = PROVIDERS[provider];
	return (
		<Sub>
			<Trigger disabled={busy || agentChangeWaits(agent)}>
				<ProviderGlyph provider={provider} /> {t("agents.chat.recovery.goOnWith", { provider: label })}
			</Trigger>
			<Content className="w-64 max-w-[calc(100vw-1rem)]">
				<Label className="whitespace-normal text-xs font-normal text-muted-foreground">
					{t("agents.chat.recovery.goOnWithNote", { provider: label })}
				</Label>
				{pool.map((account) => (
					<Item
						key={account.id}
						className="items-start"
						disabled={account.reading?.signedIn === false || account.blocked !== undefined}
						// A question of the move takes the focus after the closing
						// menu gave it back.
						onSelect={() =>
							window.setTimeout(
								() =>
									void moveAgentToProvider({
										agentId: agent.id,
										backendProfileId: agentManagerBackendProfileId(agent),
										provider,
										credentialId: account.id,
									}),
								0,
							)
						}
					>
						<AccountRowLabel account={account} provider={provider} limit={limitOf(account)} localUsage={localUsage} />
					</Item>
				))}
			</Content>
		</Sub>
	);
}
