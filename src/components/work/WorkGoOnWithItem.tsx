import { AccountRowLabel, useAccountRowLimit } from "@/components/agents/AccountRowLabel";
import { useProviderMoveLogins } from "@/components/agents/chat/useProviderMove";
import { ProviderGlyph } from "@/components/agents/ProviderLogo";
import { useAgentServerElsewhere } from "@/components/agents/useAgentRowFacts";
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
import { accountChoiceLabel } from "@/lib/agents/agentAccountChoices";
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import { moveAgentToProvider } from "@/lib/agents/agentProviderMoveRequest";
import { agentChangeWaits } from "@/lib/agents/agentRuntimeAtRest";
import { t } from "@/lib/i18n";
import { type Agent, PROVIDERS } from "@/types";

/** "Go on with …" in a Work menu (#2857): the same agent, in the same
 * conversation, in the view it has, on a login of another provider. Only for
 * agents whose backend can move them. What the person can change, such as
 * Plan, keeps the entry shown and says what to do. */
export function WorkGoOnWithItem({ agent, dropdown }: { agent: Agent; dropdown: boolean }) {
	const moves = agent.interactionProfile?.kind === "structured_protocol" || agent.runtimeBinding?.runtime === "hmux_managed_v1";
	return moves ? (
		<GoOnWithItem agent={agent} dropdown={dropdown} />
	) : null;
}

function GoOnWithItem({ agent, dropdown }: { agent: Agent; dropdown: boolean }) {
	const { launch, project, accounts, busy } = useWorkLaunchSelection(agent);
	const own = useAgentAccountChoices(agent, { accounts, project }, true);
	const current = own.current(agentCredentialReferenceId(agent));
	const host = useAgentServerElsewhere(agent.id);
	const { shown } = useProviderMoveLogins(agent, {
		accounts,
		project,
		own,
		currentCredentialId: current?.id,
		permissionMode: launch?.loaded ? launch.permissionMode : undefined,
		atRest: true,
	});
	const localUsage = !own.backend;
	const limitOf = useAccountRowLimit(shown?.provider ?? agent.provider, { open: shown !== undefined, localUsage });
	if (!shown || shown.logins.length === 0) return null;
	const { provider, logins, held, outsideGroup } = shown;
	const Sub = dropdown ? DropdownMenuSub : ContextMenuSub;
	const Trigger = dropdown ? DropdownMenuSubTrigger : ContextMenuSubTrigger;
	const Content = dropdown ? DropdownMenuSubContent : ContextMenuSubContent;
	const Label = dropdown ? DropdownMenuLabel : ContextMenuLabel;
	const Item = dropdown ? DropdownMenuItem : ContextMenuItem;
	const { label } = PROVIDERS[provider];
	const source = current ? accountChoiceLabel(current) : t("agents.account.defaultCli");
	return (
		<Sub>
			<Trigger disabled={busy || agentChangeWaits(agent)}>
				<ProviderGlyph provider={provider} /> {t("agents.chat.recovery.goOnWith", { provider: label })}
			</Trigger>
			<Content className="w-64 max-w-[calc(100vw-1rem)]">
				<Label className="whitespace-normal text-xs font-normal text-muted-foreground">
					{held === "plan"
						? t("agents.move.leavePlanFirst", { provider: label })
						: held === "outdated"
							? host
								? t("agents.move.updateServerFirst", { provider: label, host })
								: t("agents.move.updateHereFirst", { provider: label })
							: t("agents.chat.recovery.goOnWithNote", { provider: label })}
				</Label>
				{logins.map((account) => (
					<Item
						key={account.id}
						className="items-start"
						disabled={
							held !== undefined ||
							outsideGroup(account.id) ||
							account.reading?.signedIn === false ||
							account.blocked !== undefined
						}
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
										accountName: accountChoiceLabel(account),
									}),
								0,
							)
						}
					>
						<AccountRowLabel
							account={account}
							provider={provider}
							limit={limitOf(account)}
							localUsage={localUsage}
							note={
								!held && outsideGroup(account.id)
									? t("agents.recovery.notInGroupWith", { target: accountChoiceLabel(account), source })
									: undefined
							}
						/>
					</Item>
				))}
			</Content>
		</Sub>
	);
}
