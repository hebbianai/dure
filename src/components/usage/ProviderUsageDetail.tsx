// Settings → Stats & Usage provider detail: the active account, every
// registered credential, and the same usage readout as the badge popover,
// drawn from the shared ProviderUsageView (useProviderUsageState).

import { Check } from "lucide-react";
import type { ReactNode } from "react";
import { Titled } from "@/components/ui/tooltip";
import { Button } from "@/components/ui/button";
import {
	type CollectorInstall,
	CollectorInstallAction,
	ProviderUsageReadout,
	UsageDivider,
} from "@/components/usage/ProviderUsageReadout";
import { t } from "@/lib/i18n";
import type { ClaudeCollectorState, UsageRecentReport } from "@/lib/ipc";
import { useLoginIdentity } from "@/lib/agents/loginIdentity";
import {
	activeAccount,
	agentAccount,
	providerLoginCmd,
} from "@/lib/agents/providers";
import {
	accountSnapshotForCredential,
	accountSnapshotFreshness,
	applyCodexSnapshot,
} from "@/lib/usage/accountUsageSnapshots";
import type { ProviderUsageView } from "@/lib/usage/providerUsageView";
import { codexAccountUsage } from "@/lib/usage/usageAccounts";
import { fmtAgo, fmtReset } from "@/lib/usage/usageMeter";
import { cn } from "@/lib/utils";
import { openCommandTerminalOn } from "@/lib/workspace/dock/openCommandTerminal";
import { getDockview } from "@/lib/workspace/dock/dockRegistry";
import {
	useClaudeUsageView,
	useCodexUsageView,
	useProviderCredentialListState,
	useUsageAccountPaneAgent,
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
	dataSlot,
}: {
	provider: Provider;
	summaryFor?: (profile: CredentialProfile) => CredentialSummary;
	dataSlot?: string;
}) {
	const { accounts, activeId, activeSpaceId, setActiveAccount } =
		useProviderCredentialListState(provider);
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
					dataSlot={dataSlot}
					onSelect={() => setActiveAccount(provider, profile.id)}
					onLogin={() => {
						const api = getDockview(activeSpaceId);
						if (!api) return;
						openCommandTerminalOn(api, {
							title: t("common.loginWithName", { name: profile.name }),
							command: providerLoginCmd(provider, profile.account),
							closeOnSuccess: true,
						});
					}}
				/>
			))}
		</div>
	);
}

function CredentialRow({
	provider,
	dir,
	name,
	active,
	summary,
	dataSlot,
	onSelect,
	onLogin,
}: {
	provider: Provider;
	dir: string | undefined;
	name: string;
	active: boolean;
	summary?: CredentialSummary;
	dataSlot?: string;
	onSelect: () => void;
	onLogin: () => void;
}) {
	const identity = useLoginIdentity(provider, dir);
	const detail = [identity?.email, identity?.plan].filter(Boolean).join(" · ");
	return (
		<div className="flex min-w-0 items-start gap-1">
			<Titled title={active ? undefined : t("usage.account.makeActive")}>
				<button
					type="button"
					onClick={onSelect}
					disabled={active}
					aria-pressed={active}
					data-slot={dataSlot}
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
					aria-label={t("common.loginWithName", { name })}
				>
					{t("common.login")}
				</Button>
			)}
		</div>
	);
}

/** 등록된 Codex subscription을 한 화면에서 비교한다. 사용하지 않은 계정도
 * App Server snapshot을 쓰며, 새 probe 실패 시 마지막 성공값과 수집 시각을
 * 그대로 보여준다. */
function CodexCredentialUsageList({
	u5,
	nowSec,
}: {
	u5: UsageRecentReport;
	nowSec: number;
}) {
	return (
		<ProviderCredentialList
			provider="codex"
			dataSlot="codex-subscription-usage"
			summaryFor={(profile) =>
				codexCredentialUsageSummary(profile.id, u5, nowSec)
			}
		/>
	);
}

function codexCredentialUsageSummary(
	id: string | undefined,
	u5: UsageRecentReport,
	nowSec: number,
): CredentialSummary {
	const snapshot = accountSnapshotForCredential(u5.codexAccountSnapshots, id);
	// 전체 fallback은 어느 credential 것인지 증명하지 못한다. 목록의 각 행에
	// 같은 전역 값을 복제하지 않고, 저널로 귀속된 값만 세션 fallback으로 쓴다.
	const logged = codexAccountUsage(u5.codexAccounts, id)?.usage ?? {
		...u5.codex,
		usedPercent: null,
		usedPercentWeekly: null,
		resetsAt: null,
		weeklyResetsAt: null,
		usedPercentCapturedAt: null,
		rateLimits: [],
	};
	const usage = applyCodexSnapshot(logged, snapshot);
	const shortReset = fmtReset(usage.resetsAt, nowSec);
	const weeklyReset = fmtReset(usage.weeklyResetsAt, nowSec);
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
	const capturedAgo = fmtAgo(snapshot?.capturedAt, nowSec);
	const freshness = accountSnapshotFreshness(snapshot, nowSec);
	const source = snapshot?.capturedAt
		? snapshot.error
			? t("usage.source.refreshFailedKeepLast")
			: freshness === "stale"
				? t("usage.source.lastValueAgo", { ago: capturedAgo ?? "—" })
				: t("usage.source.checkedAgo", { ago: capturedAgo ?? "—" })
		: snapshot?.error
			? limits
				? t("usage.source.refreshFailedSessionRecord")
				: t("usage.status.checkFailed")
			: limits
				? t("usage.source.sessionRecord")
				: t("usage.status.noneObserved");
	return { limits, source, warning: Boolean(snapshot?.error) };
}

/** Which account credential the usage shown belongs to: the selected pane's
 *  agent account first, else the provider's active account. It uses the
 *  same canonical resolver as spawning (agentAccount: credentialId >
 *  accountId > active), so the display and the real credential never split.
 *  The login email and plan come from the read-only account_login_identity
 *  IPC; only the settings page mounts this, never the always-on badge. */
export function UsageAccountRow({ provider }: { provider: Provider }) {
	const paneAgent = useUsageAccountPaneAgent(provider);
	const account = paneAgent ? agentAccount(paneAgent) : activeAccount(provider);
	const identity = useLoginIdentity(provider, account?.dir || undefined);
	const detail = [identity?.email, identity?.plan].filter(Boolean).join(" · ");
	return (
		<>
			<UsageRow
				label={paneAgent ? t("usage.account.selectedPane") : t("usage.account.active")}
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

function UsageDetail({
	provider,
	view,
	credentials,
	install,
}: {
	provider: Provider;
	view: ProviderUsageView;
	credentials: ReactNode;
	install?: CollectorInstall;
}) {
	return (
		<div
			data-slot="provider-usage-detail"
			data-provider={provider}
			className="flex w-full max-w-usage-popover-width flex-col"
		>
			<div className="flex flex-col gap-0.5 px-2 pb-1">
				<UsageAccountRow provider={provider} />
				{credentials}
			</div>
			<UsageDivider />
			<ProviderUsageReadout provider={provider} view={view} />
			{view.offerCollectorInstall && install && (
				<>
					<UsageDivider />
					<CollectorInstallAction {...install} />
				</>
			)}
		</div>
	);
}

export function ClaudeUsageDetail({
	u5,
	u24,
	nowSec,
	collector,
	installing,
	onInstall,
}: {
	u5: UsageRecentReport;
	u24: UsageRecentReport | null;
	nowSec: number;
	collector: ClaudeCollectorState | null;
	installing: boolean;
	onInstall: () => void;
}) {
	const view = useClaudeUsageView(u5, u24, nowSec, collector);
	return (
		<UsageDetail
			provider="claude"
			view={view}
			credentials={<ProviderCredentialList provider="claude" />}
			install={{ installing, onInstall }}
		/>
	);
}

export function CodexUsageDetail({
	u5,
	u24,
	nowSec,
}: {
	u5: UsageRecentReport;
	u24: UsageRecentReport | null;
	nowSec: number;
}) {
	const view = useCodexUsageView(u5, u24, nowSec);
	return (
		<UsageDetail
			provider="codex"
			view={view}
			credentials={<CodexCredentialUsageList u5={u5} nowSec={nowSec} />}
		/>
	);
}
