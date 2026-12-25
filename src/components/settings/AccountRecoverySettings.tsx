import { ArrowDown, ArrowUp, Plus } from "lucide-react";
import { useBackendSignIn } from "@/components/agents/useBackendSignIn";
import { BackendServerSelect } from "@/components/common/BackendServerSelect";
import { SettingRow } from "@/components/settings/SettingsSection";
import {
	type AccountRecoveryInitialTarget,
	useAccountRecoverySettings,
} from "@/components/settings/useAccountRecoverySettings";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { SelectField, SelectOption } from "@/components/ui/select-field";
import { Switch } from "@/components/ui/switch";
import { accountChoiceName } from "@/lib/agents/agentAccountChoices";
import type { RecoveryChoiceObservation } from "@/lib/agents/accountRecoveryOverview";
import { supportsLimitResetContinuation } from "@/lib/agents/providers";
import { currentLang, t } from "@/lib/i18n";
import {
	accountLimitLines,
	usageDurationLabel,
} from "@/lib/usage/usageLabels";
import { cn } from "@/lib/utils";
import { type Agent, PROVIDERS, type Provider } from "@/types";

const MAX_NAMED_AGENTS = 3;

function formatRunningAgentNames(agents: readonly Agent[]): string {
	const shown = agents
		.slice(0, MAX_NAMED_AGENTS)
		.map((agent) => agent.name)
		.join(", ");
	const remaining = agents.length - MAX_NAMED_AGENTS;
	return remaining > 0 ? `${shown} +${remaining}` : shown;
}

function RecoveryUsageBadge({
	observation,
	nowSec,
}: {
	observation: RecoveryChoiceObservation;
	nowSec: number;
}) {
	if (observation.signedIn === false) {
		return (
			<span className="shrink-0 text-meta font-medium text-status-warn">
				{t("agents.status.signedOut")}
			</span>
		);
	}
	const { meter } = observation;
	if (!meter) {
		return (
			<span className="shrink-0 text-meta text-muted-foreground">
				{t("usage.status.noneObserved")}
			</span>
		);
	}
	const lines = accountLimitLines(
		meter,
		t("usage.limit.another"),
		nowSec,
		currentLang(),
	);
	const general =
		meter.pct != null && meter.window != null
			? (() => {
					const reset = usageDurationLabel(meter.resetLabel);
					const windowLabel =
						meter.window === "weekly"
							? t("usage.window.weekly")
							: t("usage.window.fiveHour");
					return {
						label: reset
							? `${windowLabel} · ${t("usage.reset.inlineShort", { reset })}`
							: windowLabel,
						pct: meter.pct,
					};
				})()
			: lines.generalReset;
	if (!general) {
		return (
			<span className="shrink-0 text-meta text-muted-foreground">
				{t("usage.status.noneObserved")}
			</span>
		);
	}
	return (
		<span
			data-slot="recovery-account-usage"
			className="flex shrink-0 items-baseline gap-1.5 text-right whitespace-nowrap"
		>
			<span className="text-meta text-muted-foreground">{general.label}</span>
			{general.pct != null && (
				<span
					className={cn(
						"font-mono text-xs tabular-nums",
						general.pct >= 80 ? "font-medium text-status-warn" : "text-foreground",
					)}
				>
					{Math.round(general.pct)}%
				</span>
			)}
		</span>
	);
}

export function AccountRecoverySettings({
	initialBackendId,
	initialProvider,
}: {
	initialBackendId?: string;
	initialProvider?: Provider;
} = {}) {
	const initial: AccountRecoveryInitialTarget | undefined =
		initialBackendId || initialProvider
			? { backendId: initialBackendId, provider: initialProvider }
			: undefined;
	const state = useAccountRecoverySettings(initial);
	const busy = state.loading || state.saving;
	const signIn = useBackendSignIn({
		provider: state.provider,
		backend: state.remote,
		server: state.remote?.name,
		accounts: state.options,
		onSignedIn: () => void state.reloadAccounts(),
	});
	const nowSec = Date.now() / 1000;
	const observations = [...state.observations].sort((a, b) => {
		const position = (id: string) =>
			state.selected.includes(id)
				? state.selected.indexOf(id)
				: state.selected.length;
		return position(a.choice.id) - position(b.choice.id);
	});
	const hasUnselected = observations.some(
		(item) => !state.selected.includes(item.choice.id),
	);
	function move(id: string, offset: number) {
		state.setSelected((current) => {
			const next = [...current];
			const index = next.indexOf(id);
			if (index < 0 || index + offset < 0 || index + offset >= next.length)
				return current;
			[next[index], next[index + offset]] = [next[index + offset], next[index]];
			return next;
		});
	}
	const defaultAgentsProtected =
		state.enabled && state.selected.length > 0;
	return (
		<div className="space-y-3" data-slot="account-recovery-settings">
			<SettingRow
				title={t("settings.recovery.title")}
				desc={t("settings.recovery.description")}
			>
				<Switch
					checked={state.enabled}
					disabled={busy || !state.ready}
					onCheckedChange={state.setEnabled}
					aria-label={t("settings.recovery.title")}
				/>
			</SettingRow>
			{supportsLimitResetContinuation(state.provider) && (
				<SettingRow
					title={t("settings.recovery.continueAfterReset")}
					desc={t("settings.recovery.continueAfterResetDescription")}
				>
					<Switch
						checked={state.continueAfterReset}
						disabled={busy || !state.ready}
						onCheckedChange={state.setContinueAfterReset}
						aria-label={t("settings.recovery.continueAfterReset")}
					/>
				</SettingRow>
			)}
			<div className="flex flex-wrap items-end gap-3">
				<BackendServerSelect
					profiles={state.profiles}
					value={state.backendId}
					label={t("settings.recovery.server")}
					labelOf={state.profileLabel}
					onChange={state.setBackendId}
					disabled={busy}
				/>
				<SelectField
					value={state.provider}
					disabled={busy}
					onValueChange={(value) => state.setProvider(value as Provider)}
					aria-label={t("settings.recovery.provider")}
					className="w-40"
				>
					{state.supportedProviders.map((provider) => (
						<SelectOption key={provider} value={provider}>
							{PROVIDERS[provider].label}
						</SelectOption>
					))}
				</SelectField>
			</div>
			{state.ready && state.defaultLoginAgents.length > 0 && (
				<p
					data-slot="recovery-default-login-agents"
					className={cn(
						"text-xs",
						defaultAgentsProtected
							? "text-muted-foreground"
							: "text-status-warn",
					)}
				>
					{t(
						defaultAgentsProtected
							? "settings.recovery.defaultLoginProtected"
							: "settings.recovery.defaultLoginRunning",
						{
							count: state.defaultLoginAgents.length,
							names: formatRunningAgentNames(state.defaultLoginAgents),
						},
					)}
				</p>
			)}
			{state.ready && (
				<div className="space-y-2">
					<div className="flex items-center justify-between gap-2">
						<p className="text-xs text-muted-foreground">
							{t("settings.recovery.accounts")}
						</p>
						<div className="flex shrink-0 items-center gap-1">
							{hasUnselected && observations.length > 1 && (
								<Button
									size="xs"
									variant="ghost"
									disabled={busy}
									onClick={state.allowAll}
								>
									{t("settings.recovery.allowAll")}
								</Button>
							)}
							{signIn.actions && (
								<Button
									size="xs"
									variant="outline"
									disabled={busy}
									onClick={signIn.actions.add}
								>
									<Plus />
									{t("agents.account.add")}
								</Button>
							)}
						</div>
					</div>
					{observations.length === 0 && (
						<p className="text-xs text-muted-foreground">
							{t("settings.recovery.empty")}
						</p>
					)}
					{observations.map((observation) => {
						const { choice, runningAgents } = observation;
						const signInAgain = signIn.actions?.again(choice);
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
									<div className="flex min-w-0 items-baseline justify-between gap-3">
										<label className="flex min-w-0 items-center gap-2">
											<input
												type="checkbox"
												checked={state.selected.includes(account.id)}
												disabled={busy}
												onChange={(event) =>
													state.setSelected((current) =>
														event.target.checked
															? [...current, account.id]
															: current.filter((id) => id !== account.id),
													)
												}
											/>
											<span className="truncate">{account.name}</span>
											{named.id && (
												<span className="shrink-0 font-mono text-meta text-muted-foreground">
													{named.id}
												</span>
											)}
										</label>
										<span className="flex shrink-0 items-center gap-2">
											<RecoveryUsageBadge
												observation={observation}
												nowSec={nowSec}
											/>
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
										</span>
									</div>
									{runningAgents.length > 0 && (
										<span
											data-slot="recovery-account-running"
											className="truncate pl-5 text-meta text-muted-foreground"
										>
											{t("settings.recovery.runningAgents", {
												count: runningAgents.length,
												names: formatRunningAgentNames(runningAgents),
											})}
										</span>
									)}
								</div>
								{state.selected.includes(account.id) && (
									<span className="flex shrink-0 items-center">
										<Button
											variant="ghost"
											size="icon-xs"
											disabled={
												busy || state.selected.indexOf(account.id) === 0
											}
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
											disabled={
												busy ||
												state.selected.indexOf(account.id) ===
													state.selected.length - 1
											}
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
			<p className="text-xs text-muted-foreground">
				{t("settings.recovery.orderHint")}
			</p>
			{state.error && <Alert>{state.error}</Alert>}
			<div className="flex gap-2">
				<Button
					size="sm"
					disabled={busy || !state.ready}
					onClick={() => void state.save()}
				>
					{t("common.save")}
				</Button>
				<Button
					size="sm"
					variant="ghost"
					disabled={busy}
					onClick={state.refresh}
				>
					{t("common.refresh")}
				</Button>
			</div>
			{signIn.dialog}
		</div>
	);
}
