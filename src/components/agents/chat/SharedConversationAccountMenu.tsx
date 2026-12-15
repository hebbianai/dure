import { KeyRound } from "lucide-react";
import { useState } from "react";
import { AccountsDialog } from "@/components/agents/AccountsDialog";
import { CredentialAccountMenu } from "@/components/agents/CredentialAccountMenu";
import { useSharedConversationAccountsState } from "@/components/agents/chat/useSharedConversationAccountsState";
import { DureLoader } from "@/components/ui/dure-loader";
import { ToolbarControl } from "@/components/ui/toolbar-control";
import { backendAddLoginCommand } from "@/lib/agents/agentAccountChoices";
import { useBackendLogins } from "@/lib/agents/backendLoginRegistry";
import type { SharedAgentConversationTarget } from "@/lib/agents/chat/sharedAgentConversation";
import { sharedConversationChoices } from "@/lib/agents/chat/sharedConversationAccounts";
import { t } from "@/lib/i18n";
import type { Provider } from "@/types";

export function SharedConversationAccountMenu({
	target,
	provider,
	selectedId,
	currentName,
	busy,
	disabled,
	open,
	onOpenChange,
	onSelect,
}: {
	target: SharedAgentConversationTarget;
	provider: Provider;
	selectedId: string | null;
	currentName: string;
	busy: boolean;
	disabled: boolean;
	open: boolean;
	onOpenChange(open: boolean): void;
	onSelect(id: string | null, name: string): void;
}) {
	const localAccounts = useSharedConversationAccountsState();
	const local = target.authority.target.source === "local";
	const [manageOpen, setManageOpen] = useState(false);
	// Read while the menu is open; a remote server observes its logins.
	const logins = useBackendLogins(
		open ? target.authority.profileId : undefined,
		provider,
		{ routeAuthority: target.authority, open, observe: !local },
	);
	const accounts =
		logins.registry &&
		sharedConversationChoices(target, provider, logins.registry, localAccounts);
	const loadError = logins.failed;
	// The conversation's account may be one login's other ID.
	const current = selectedId && (accounts?.choiceOf(selectedId) ?? selectedId);
	const choices = (accounts?.choices ?? []).map((account) => ({
		...account,
		dir: local
			? localAccounts.find(
					(candidate) =>
						candidate.id === account.id && candidate.provider === provider,
				)?.dir
			: undefined,
	}));
	return (
		<>
			<CredentialAccountMenu
				open={open}
				onOpenChange={onOpenChange}
				provider={provider}
				accounts={choices}
				currentAccountId={current}
				localUsage={local}
				hostName={local ? undefined : target.authority.profileId}
				disabled={disabled}
				loading={open && logins.loading}
				checking={logins.observing}
				loadFailure={
					loadError
						? {
								message: t("agents.runtime.switchFailed"),
								retry: logins.retry,
							}
						: undefined
				}
				addLogin={
					local
						? undefined
						: backendAddLoginCommand(provider, target.authority.profileId)
				}
				onSwitch={(id) => {
					if (id === current) return;
					onSelect(
						id,
						id === null
							? t("agents.account.defaultCli")
							: choices.find((account) => account.id === id)!.name,
					);
				}}
				onManageAccounts={local ? () => setManageOpen(true) : undefined}
				trigger={
					<ToolbarControl
						label={t("common.paneAccount")}
						title={busy ? t("agents.account.switchInProgress") : currentName}
						aria-busy={busy}
						icon={
							busy ? (
								<DureLoader size={14} decorative />
							) : (
								<KeyRound className="size-3.5" />
							)
						}
					/>
				}
			/>
			{manageOpen && <AccountsDialog onClose={() => setManageOpen(false)} />}
		</>
	);
}
