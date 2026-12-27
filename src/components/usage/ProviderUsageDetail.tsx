import { codexSignInHome } from "@/lib/agents/providers";
import { CodexSignInNote } from "@/components/agents/CodexSignInNote";
// Settings → Stats & Usage provider detail: the active account, every
// registered credential, and the same usage readout as the badge popover,
// drawn from the shared ProviderUsageView (useProviderUsageState).

import { Check } from "lucide-react";
import { useSignInDialog } from "@/components/agents/useSignInDialog";
import { Titled } from "@/components/ui/tooltip";
import { Button } from "@/components/ui/button";
import {
	type CollectorInstall,
	CollectorInstallAction,
	ProviderUsageReadout,
	UsageDivider,
} from "@/components/usage/ProviderUsageReadout";
import { t } from "@/lib/i18n";
import type { UsageRecentReport } from "@/lib/ipc";
import { signInTitle } from "@/lib/agents/chat/chatSignIn";
import { useLoginIdentity } from "@/lib/agents/loginIdentity";
import { providerSignIn } from "@/lib/agents/providerSignIn";
import { withCodexCheck } from "@/lib/usage/accountUsageMeter";
import {
	accountCheckFreshness,
	accountLoginUsage,
	accountUsageCheck,
} from "@/lib/usage/accountUsageSnapshots";
import type { UsageRefreshProvider } from "@/lib/usage/recentUsageClient";
import { codexAccountUsage } from "@/lib/usage/usageAccounts";
import { usageDurationLabel } from "@/lib/usage/usageLabels";
import { fmtAgo, fmtReset } from "@/lib/usage/usageMeter";
import { cn } from "@/lib/utils";
import {
	type ProviderUsageReports,
	useProviderCredentialListState,
	useProviderUsageView,
	useUsageAccount,
} from "@/components/usage/useProviderUsageState";
import { PROVIDERS, type AccountProfile, type Provider } from "@/types";

/** Every credential registered for the provider, with its name, email and
 *  plan; clicking one makes it the provider's active account through the
 *  same activeAccounts store action as Settings → Accounts, so the two never
 *  disagree. Each list holds only its own provider's credentials. */
interface CredentialProfile {
	id: string | undefined;
	dir: string | undefined;
	name: string;
	account?: AccountProfile;
}

interface CredentialSummary {
	limits: string;
	source: string;
	warning?: boolean;
}

function ProviderCredentialList({
	provider,
	summaryFor,
}: {
	provider: Provider;
	summaryFor?: (profile: CredentialProfile) => CredentialSummary;
}) {
	const { accounts, activeId, setActiveAccount } =
		useProviderCredentialListState(provider);
	const terminal = useSignInDialog();
	const pool = accounts.filter((a) => a.provider === provider);
	if (pool.length === 0) return null;
	const profiles: CredentialProfile[] = [
		{ id: undefined, dir: undefined, name: t("common.default") },
		...pool.map((account) => ({
			id: account.id,
			dir: account.dir,
			name: account.name,
			account,
		})),
	];
	return (
		<div
			className={cn(
				"mt-1 flex flex-col border-t border-border/60 pt-1",
				summaryFor ? "gap-1" : "gap-0.5",
			)}
		>
			{profiles.map((profile) => (
				<CredentialRow
					key={profile.id ? `credential:${profile.id}` : "default"}
					provider={provider}
					dir={profile.dir}
					name={profile.name}
					active={activeId === profile.id}
					summary={summaryFor?.(profile)}
					onSelect={() => setActiveAccount(provider, profile.id)}
					onLogin={() =>
						void terminal.open(
							providerSignIn(provider, profile.name, profile.account),
						)
					}
				/>
			))}
			{terminal.dialog}
		</div>
	);
}

function CredentialRow({
	provider,
	dir,
	name,
	active,
	summary,
	onSelect,
	onLogin,
}: {
	provider: Provider;
	dir: string | undefined;
	name: string;
	active: boolean;
	summary?: CredentialSummary;
	onSelect: () => void;
	onLogin: () => void;
}) {
	const identity = useLoginIdentity(provider, dir);
	const detail = [identity?.email, identity?.plan].filter(Boolean).join(" · ");
	return (
		<div className="flex min-w-0 flex-wrap items-start gap-1">
			<Titled title={active ? undefined : t("usage.account.makeActive")}>
				<button
					type="button"
					onClick={onSelect}
					disabled={active}
					aria-pressed={active}
					data-slot={summary && `${provider}-subscription-usage`}
					aria-label={`${PROVIDERS[provider].label} ${name}`}
					className={cn(
						"flex min-w-0 flex-1 flex-col rounded text-left transition-colors",
						summary ? "gap-0.5 px-1.5 py-1" : "px-1 py-0.5",
						active
							? summary
								? "cursor-default bg-accent/60"
								: "cursor-default"
							: "hover:bg-accent",
					)}
				>
					<span className="flex w-full min-w-0 items-baseline justify-between gap-2 text-[11px]">
						<span className="flex min-w-0 items-center gap-1 text-muted-foreground">
							{active && (
								<Check className="size-2.5 shrink-0 text-foreground" />
							)}
							<span
								className={cn(
									"truncate",
									active && "font-semibold text-foreground",
								)}
							>
								{name}
							</span>
						</span>
						<span
							className={cn(
								"truncate text-muted-foreground",
								summary
									? "text-[10px]"
									: "font-mono text-[11px] tabular-nums",
								!summary && active && "text-foreground",
							)}
						>
							{detail || "—"}
						</span>
					</span>
					{summary && (
						<span className="flex w-full items-baseline justify-between gap-2 font-mono text-[10px] tabular-nums">
							<span
								className={cn(
									summary.limits
										? "text-foreground"
										: "text-muted-foreground",
								)}
							>
								{summary.limits || "—"}
							</span>
							<span
								className={cn(
									"truncate",
									summary.warning
										? "text-status-warn"
										: "text-muted-foreground",
								)}
							>
								{summary.source}
							</span>
						</span>
					)}
				</button>
			</Titled>
			{identity?.status === "unauthenticated" && (
				<Button
					type="button"
					size="xs"
					variant="outline"
					className="mt-0.5 shrink-0"
					onClick={onLogin}
					aria-label={signInTitle(provider, name)}
				>
					{t("common.login")}
				</Button>
			)}
			{identity?.status === "unauthenticated" && (
				<CodexSignInNote home={codexSignInHome(provider, dir)} />
			)}
		</div>
	);
}

function codexCredentialUsageSummary(
	id: string | undefined,
	u5: UsageRecentReport,
	nowSec: number,
): CredentialSummary {
	const login = accountLoginUsage(u5.codexLogins, id);
	const check = accountUsageCheck(login);
	// 전체 fallback은 어느 credential 것인지 증명하지 못한다. 목록의 각 행에
	// 같은 전역 값을 복제하지 않고, 저널로 귀속된 값만 세션 fallback으로 쓴다.
	const logged = codexAccountUsage(u5.codexAccounts, id)?.usage ?? {
		...u5.codex,
		usedPercent: null,
		usedPercentWeekly: null,
		resetsAt: null,
		weeklyResetsAt: null,
		rateLimits: [],
	};
	const usage = withCodexCheck(logged, login, nowSec);
	const shortReset = usageDurationLabel(fmtReset(usage.resetsAt, nowSec));
	const weeklyReset = usageDurationLabel(fmtReset(usage.weeklyResetsAt, nowSec));
	const limits = [
		usage.usedPercent != null
			? `5h ${Math.round(usage.usedPercent)}%${shortReset ? ` · ${shortReset}` : ""}`
			: null,
		usage.usedPercentWeekly != null
			? `${t("usage.window.weekly")} ${Math.round(usage.usedPercentWeekly)}%${weeklyReset ? ` · ${weeklyReset}` : ""}`
			: null,
	]
		.filter(Boolean)
		.join(" / ");
	const capturedAgo = usageDurationLabel(fmtAgo(check?.capturedAt, nowSec));
	const freshness = accountCheckFreshness(check, nowSec);
	const source = check?.capturedAt
		? check.error
			? t("usage.source.refreshFailedKeepLast")
			: freshness === "stale"
				? t("usage.source.lastValueAgo", { ago: capturedAgo ?? "—" })
				: t("usage.source.checkedAgo", { ago: capturedAgo ?? "—" })
		: check?.error
			? limits
				? t("usage.source.refreshFailedSessionRecord")
				: t("usage.status.checkFailed")
			: limits
				? t("usage.source.sessionRecord")
				: t("usage.status.noneObserved");
	return { limits, source, warning: Boolean(check?.error) };
}

/** A line of use under each credential, for a provider whose check reads the
 *  ones not in use too, so that its subscriptions compare in one list. */
const CREDENTIAL_SUMMARIES: Partial<
	Record<UsageRefreshProvider, typeof codexCredentialUsageSummary>
> = { codex: codexCredentialUsageSummary };

/** Which account credential the usage shown belongs to: the selected pane's
 *  agent account first, else the provider's active account. It uses the
 *  same canonical resolver as spawning (agentAccount: credentialId >
 *  accountId > active), so the display and the real credential never split.
 *  The login email and plan come from the read-only account_login_identity
 *  IPC; only the settings page mounts this, never the always-on badge. */
export function UsageAccountRow({ provider }: { provider: Provider }) {
	const { account, ofPane } = useUsageAccount(provider);
	const identity = useLoginIdentity(provider, account?.dir || undefined);
	const detail = [identity?.email, identity?.plan].filter(Boolean).join(" · ");
	return (
		<>
			<UsageRow
				label={ofPane ? t("usage.account.selectedPane") : t("usage.account.active")}
				value={account?.name ?? t("common.default")}
			/>
			{detail && (
				<p className="-mt-0.5 truncate text-right text-[10px] leading-tight text-muted-foreground">
					{detail}
				</p>
			)}
		</>
	);
}

/** One label and value line of the account block. */
function UsageRow({ label, value }: { label: string; value: string }) {
	return (
		<div className="flex items-baseline justify-between gap-2">
			<span className="text-[11px] text-muted-foreground">{label}</span>
			<span className="font-mono text-[11px] tabular-nums text-muted-foreground">
				{value}
			</span>
		</div>
	);
}

/** One provider's active account, its registered credentials and the same
 *  usage readout as the badge popover. */
export function ProviderUsageDetail({
	provider,
	reports,
	install,
}: {
	provider: UsageRefreshProvider;
	reports: ProviderUsageReports;
	install: CollectorInstall;
}) {
	const view = useProviderUsageView(provider, reports);
	const summary = CREDENTIAL_SUMMARIES[provider];
	return (
		<div
			data-slot="provider-usage-detail"
			data-provider={provider}
			className="flex w-full max-w-usage-popover-width flex-col"
		>
			<div className="flex flex-col gap-0.5 px-2 pb-1">
				<UsageAccountRow provider={provider} />
				<ProviderCredentialList
					provider={provider}
					summaryFor={
						summary &&
						((profile) => summary(profile.id, reports.u5, reports.nowSec))
					}
				/>
			</div>
			<UsageDivider />
			<ProviderUsageReadout provider={provider} view={view} />
			{view.offerCollectorInstall && (
				<>
					<UsageDivider />
					<CollectorInstallAction {...install} />
				</>
			)}
		</div>
	);
}
