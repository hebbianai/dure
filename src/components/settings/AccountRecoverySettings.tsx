import { useState } from "react";
import { ArrowDown, ArrowUp, Plus } from "lucide-react";
import { useBackendSignIn } from "@/components/agents/useBackendSignIn";
import { Disclosure } from "@/components/ui/disclosure";
import { AccountKeepControl, AccountKeepMenu } from "./AccountKeepRow";
import { AccountUsageSummary } from "./AccountUse";
import { agentAccountUsage } from "@/lib/settings/agentAccountUsage";
import { SettingRow } from "@/components/settings/SettingsSection";
import type { useAccountRecoverySettings } from "@/components/settings/useAccountRecoverySettings";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { Titled } from "@/components/ui/tooltip";
import { accountChoiceLabel, accountChoiceName } from "@/lib/agents/agentAccountChoices";
import { recoveryMovesAccounts, supportsLimitResetContinuation } from "@/lib/agents/providers";
import { listOf, t } from "@/lib/i18n";
import { accountSignInExpiryText, accountSignedOutText } from "@/lib/usage/usageLabels";
import { cn } from "@/lib/utils";
import { type Agent, type Provider, PROVIDERS } from "@/types";

const MAX_NAMED_AGENTS = 3;

function formatRunningAgentNames(agents: readonly Agent[]): string {
	const shown = agents
		.slice(0, MAX_NAMED_AGENTS)
		.map((agent) => agent.name)
		.join(", ");
	const remaining = agents.length - MAX_NAMED_AGENTS;
	return remaining > 0 ? `${shown} +${remaining}` : shown;
}

export function RecoveryRule({ state, expanded }: {
	state: ReturnType<typeof useAccountRecoverySettings>;
	expanded?: boolean;
}) {
	const [editing, setEditing] = useState(!!expanded);
	const busy = state.loading || state.saving;
	const signIn = useBackendSignIn({
		provider: state.provider,
		backend: state.remote,
		server: state.remote?.name,
		accounts: state.options,
		onSignedIn: () => void state.reloadAccounts(),
	});
	const scope = [PROVIDERS[state.provider].label, state.server].filter(Boolean).join(" · ");
	const allowed =
		state.selected.length && state.selected.length === state.options.length
			? t("settings.agents.any")
			: state.selected.length === 1
				? t("settings.agents.chosenOne")
				: t("settings.agents.chosen", { count: state.selected.length });
	const now = Date.now() / 1000;
	const observations = state.observations
		.map((item) => ({
			...item,
			usage:
				state.remote && item.signedIn !== false
					? agentAccountUsage(state.provider, item.choice.id, now, null, item.choice.reading)
					: undefined,
		}))
		.sort((a, b) => {
			const position = (id: string) => (state.selected.includes(id) ? state.selected.indexOf(id) : state.selected.length);
			const priority = position(a.choice.id) - position(b.choice.id);
			return priority || (a.usage?.used ?? -1) - (b.usage?.used ?? -1);
		});
	const hasUnselected = observations.some((item) => !state.selected.includes(item.choice.id));
	function move(id: string, offset: number) {
		state.setSelected((current) => {
			const next = [...current];
			const index = next.indexOf(id);
			if (index < 0 || index + offset < 0 || index + offset >= next.length) return current;
			[next[index], next[index + offset]] = [next[index + offset], next[index]];
			return next;
		});
	}
	const defaultAgentsProtected = state.enabled && state.selected.length > 0;
	const reset = supportsLimitResetContinuation(state.provider) && (
		<SettingRow
			title={t("settings.recovery.continueAfterReset")}
			shownTitle={<span data-part="reset">{t("settings.recovery.continueAfterReset")}</span>}
			desc={t("settings.recovery.continueAfterResetDescription")}
		>
			<Switch
				checked={state.ready && state.continueAfterReset}
				disabled={busy || !state.ready}
				onCheckedChange={state.setContinueAfterReset}
				aria-label={t("settings.recovery.continueAfterReset")}
			/>
		</SettingRow>
	);
	// Allowed on the line of a move in a chat; here it is taken back.
	const goesOnWith = [...state.goOnWith, ...state.terminalsGoOnWith];
	const goOnWith = goesOnWith.length > 0 && (() => {
		const provider = listOf([...new Set(goesOnWith.map(({ profile }) => PROVIDERS[profile.providerId as Provider]?.label ?? profile.providerId))]);
		const title = t("agents.chat.recovery.goOnWith", { provider });
		const description = !state.terminalsGoOnWith.length
			? "settings.recovery.goOnWithDescription"
			: state.goOnWith.length
				? "settings.recovery.goOnWithDescriptionBoth"
				: "settings.recovery.goOnWithDescriptionTerminals";
		return (
			<SettingRow title={title} desc={t(description, { provider })}>
				<Switch checked={state.goesOn} disabled={busy} onCheckedChange={state.setGoesOn} aria-label={title} />
			</SettingRow>
		);
	})();
	const actions = (
		<div className="flex gap-2">
			<Button size="sm" disabled={busy || !state.ready} onClick={() => void state.save()}>
				{t("common.save")}
			</Button>
			<Button size="sm" variant="ghost" disabled={busy} onClick={state.refresh}>
				{t("common.refresh")}
			</Button>
		</div>
	);
	const hasAccounts = state.options.length > 0;
	const canRecover = recoveryMovesAccounts(state.provider);
	const noteClass = cn("text-meta text-muted-foreground", canRecover && "pl-5");
	const rows = (
		<>
			{/* In the order recovery tries them. */}
			{goOnWith}
			{reset}
			{canRecover && state.ready && state.defaultLoginAgents.length > 0 && (
				<p
					data-slot="recovery-default-login-agents"
					className={cn("text-xs", defaultAgentsProtected ? "text-muted-foreground" : "text-status-warn")}
				>
					{t(defaultAgentsProtected ? "settings.recovery.defaultLoginProtected" : "settings.recovery.defaultLoginRunning", {
						count: state.defaultLoginAgents.length,
						names: formatRunningAgentNames(state.defaultLoginAgents),
					})}
				</p>
			)}
			{state.ready && (
				<div className="space-y-2">
					{state.remote && state.backendId && (
						<div>
							<AccountKeepMenu
								profileId={state.backendId}
								providerId={state.provider}
								accountId="default"
								showName
							/>
							<AccountKeepControl
								profileId={state.backendId}
								providerId={state.provider}
								accountId="default"
							/>
						</div>
					)}
					{canRecover && hasUnselected && observations.length > 1 && (
						<Button size="xs" variant="ghost" disabled={busy} onClick={state.allowAll}>
							{t("settings.recovery.allowAll")}
						</Button>
					)}
					{observations.map((observation) => {
						const { choice, runningAgents } = observation;
						const signInAgain = signIn.actions?.again(choice);
						const expiryText =
							observation.signedIn !== false
								? accountSignInExpiryText(choice.reading?.loginExpiresAtMs)
								: null;
						const named = accountChoiceName(choice);
						// Unnamed logins differ by their IDs, also to a screen reader.
						const account = {
							id: choice.id,
							name: named.name,
							label: named.id ? `${named.name} ${named.id}` : named.name,
						};
						return (
							<div
								key={account.id}
								data-slot="recovery-account-row"
								className="flex items-start gap-2 rounded-md px-1 py-1 text-sm"
							>
								<div className="flex min-w-0 flex-1 flex-col gap-0.5">
									<div className="flex min-w-0 flex-wrap items-baseline justify-between gap-3">
										<label className="flex min-w-0 items-center gap-2">
											{canRecover && <input
												type="checkbox"
												checked={state.selected.includes(account.id)}
												disabled={busy}
												onChange={(event) =>
													state.setSelected((current) =>
														event.target.checked ? [...current, account.id] : current.filter((id) => id !== account.id),
													)
												}
											/>}
											<span className="[overflow-wrap:anywhere]">{account.name}</span>
											{named.id && (
												<span className="font-mono text-meta text-muted-foreground [overflow-wrap:anywhere]">{named.id}</span>
											)}
										</label>
										<span className="flex min-w-0 flex-wrap items-center gap-2">
											{state.remote &&
												(observation.signedIn === false ? (
													<span className="text-status-warn">
														{accountSignedOutText(
															observation.choice.reading?.signedOut,
															state.provider,
														)}
													</span>
												) : (
													<AccountUsageSummary use={observation.usage} />
												))}
											{signInAgain && (
												<Button
													size="xs"
													variant="outline"
													disabled={busy}
													aria-label={t("agents.chat.recovery.signInTo", {
														account: account.label,
													})}
													onClick={signInAgain}
												>
													{t("agents.chat.recovery.signIn")}
												</Button>
											)}
											{state.remote && state.backendId && (
												<AccountKeepMenu
													profileId={state.backendId}
													providerId={state.provider}
													accountId={account.id}
												/>
											)}
										</span>
									</div>
									{expiryText && (
										<span data-slot="recovery-account-expiry" className="pl-5 text-meta text-status-warn">
											{expiryText}
										</span>
									)}
									{state.remote && !canRecover && observation.signedIn !== false && choice.reading?.firstSetupOpen && (
										<span className="text-meta text-muted-foreground">{t("settings.accounts.antigravitySetupServer")}</span>
									)}
									{observation.usage?.note && (
										<Titled title={observation.usage.note.hint}>
											<span className={noteClass}>{observation.usage.note.label}</span>
										</Titled>
									)}
									{state.remote && state.backendId && (
										<AccountKeepControl
											profileId={state.backendId}
											providerId={state.provider}
											accountId={account.id}
										/>
									)}
									{runningAgents.length > 0 && (
										<span data-slot="recovery-account-running" className={noteClass}>
											{t("settings.recovery.runningAgents", {
												count: runningAgents.length,
												names: formatRunningAgentNames(runningAgents),
											})}
										</span>
									)}
								</div>
								{canRecover && state.options.length > 1 && state.selected.includes(account.id) && (
									<span className="flex shrink-0 items-center">
										<Button
											variant="ghost"
											size="icon-xs"
											disabled={busy || state.selected.indexOf(account.id) === 0}
											aria-label={t("settings.recovery.moveUp", {
												account: account.label,
											})}
											onClick={() => move(account.id, -1)}
										>
											<ArrowUp />
										</Button>
										<Button
											variant="ghost"
											size="icon-xs"
											disabled={busy || state.selected.indexOf(account.id) === state.selected.length - 1}
											aria-label={t("settings.recovery.moveDown", {
												account: account.label,
											})}
											onClick={() => move(account.id, 1)}
										>
											<ArrowDown />
										</Button>
									</span>
								)}
							</div>
						);
					})}
				</div>
			)}
		</>
	);
	if (!canRecover) return <>{rows}{signIn.dialog}</>;
	const editor = (hasAccounts || reset || goOnWith) && (
		<Disclosure
			label={hasAccounts ? t("settings.recovery.accounts") : `${t("settings.recovery.continueAfterReset")} · ${state.server}`}
			open={editing}
			onOpenChange={setEditing}
			bodyClassName="mt-3 flex flex-col gap-3"
		>
			{rows}
			{hasUnselected && <p className="text-xs text-muted-foreground">{t("settings.recovery.excluded")}</p>}
			{hasAccounts && <p className="text-xs text-muted-foreground">{t("settings.recovery.orderHint")}</p>}
			{actions}
		</Disclosure>
	);
	return (
		<div className="space-y-3" data-slot="account-recovery-settings">
			{hasAccounts && (
				<SettingRow title={t("settings.recovery.title")} desc={state.ready && state.enabled ? `${scope} · ${allowed}` : scope}>
					<Switch
						checked={state.ready && state.enabled}
						disabled={busy || !state.ready}
						onCheckedChange={(enabled) => {
							state.setEnabled(enabled);
							setEditing(true);
						}}
						aria-label={t("settings.recovery.title")}
					/>
				</SettingRow>
			)}
			{state.error && <Alert>{state.error}</Alert>}
			{hasAccounts && (
				<p className="text-xs text-muted-foreground [overflow-wrap:anywhere]">
					{state.options.length === 1
						? t("settings.recovery.oneAccount", { account: accountChoiceLabel(state.options[0]) })
						: t("settings.recovery.description")}
				</p>
			)}
			{editor}
			{state.ready && !hasAccounts && <p className="text-xs text-muted-foreground">{t("settings.recovery.addFirst")}</p>}
			{signIn.actions && (
				<Button size="sm" variant="outline" disabled={busy} onClick={signIn.actions.add}>
					<Plus />
					{t("settings.accounts.add")}
				</Button>
			)}
			{signIn.dialog}
		</div>
	);
}
