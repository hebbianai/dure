// A provider's usage readout — limit bars, token rows and notices — drawn
// from its ProviderUsageView. The badge popover and Settings → Stats & Usage
// both render it, so they show the same rows in the same words.
import type { ReactNode } from "react";
import { t } from "@/lib/i18n";
import type {
	ProviderUsageView,
	UsageLimitRow,
	UsageMetricRow,
} from "@/lib/usage/providerUsageView";
import { cn } from "@/lib/utils";
import type { Provider } from "@/types";

export function UsageDivider() {
	return (
		<div
			className="flex h-usage-popover-divider items-center"
			aria-hidden="true"
		>
			<div className="h-px w-full bg-glass-pane-border" />
		</div>
	);
}

export interface UsageAction {
	label: string;
	detail: ReactNode;
	disabled?: boolean;
	onClick: () => void;
}

export function UsageActionRow({ label, detail, disabled, onClick }: UsageAction) {
	return (
		<button
			type="button"
			disabled={disabled}
			onClick={onClick}
			className="flex h-7 w-full items-center justify-between rounded-sm px-2 text-xs font-medium outline-none hover:bg-glass-menu-hover focus-visible:bg-glass-menu-hover focus-visible:ring-1 focus-visible:ring-ring disabled:opacity-50"
		>
			{label}
			{detail}
		</button>
	);
}

/** Installs the statusLine collector that measures Claude's limit %. */
export interface CollectorInstall {
	installing: boolean;
	onInstall: () => void;
}

export function CollectorInstallAction({
	installing,
	onInstall,
}: CollectorInstall) {
	return (
		<UsageActionRow
			label={
				installing ? t("common.installing") : t("usage.collector.install")
			}
			detail={
				<span aria-hidden="true" className="font-normal text-muted-foreground">
					statusLine
				</span>
			}
			disabled={installing}
			onClick={onInstall}
		/>
	);
}

function Metric({ label, value, mutedValue }: UsageMetricRow) {
	return (
		<div className="flex h-7 items-center justify-between gap-3 px-2 text-xs">
			<span className="min-w-0 truncate text-muted-foreground">{label}</span>
			{value && (
				<span
					className={cn(
						"shrink-0 tabular-nums",
						mutedValue ? "font-normal text-muted-foreground" : "font-mono",
					)}
				>
					{value}
				</span>
			)}
		</div>
	);
}

function Limit({ provider, limit }: { provider: Provider; limit: UsageLimitRow }) {
	const dataSlot =
		limit.kind === "model" ? `${provider}-model-limit` : "usage-popover-limit";
	// A window that reset with no reading since is one line, its reset where
	// the share would be, and no bar: an empty one would read as 0%.
	if (limit.pct == null) {
		return (
			<div
				data-slot={dataSlot}
				className="grid h-7 grid-cols-[minmax(0,1fr)_auto] items-center gap-2 px-2 text-meta"
			>
				<span className="min-w-0 truncate">{limit.label}</span>
				<span className="truncate text-muted-foreground">{limit.reset}</span>
			</div>
		);
	}
	return (
		<div data-slot={dataSlot} className="h-usage-popover-limit">
			<div className="grid h-7 grid-cols-[minmax(0,1fr)_auto_2rem] items-center gap-2 px-2 text-meta">
				<span className="min-w-0 truncate">{limit.label}</span>
				<span className="truncate text-muted-foreground">{limit.reset}</span>
				<span className="text-right font-mono tabular-nums">{limit.value}</span>
			</div>
			<div className="h-usage-popover-track px-2">
				<div className="h-0.75 w-full overflow-hidden rounded-full bg-border">
					<div
						data-slot="usage-popover-limit-value"
						data-reached={limit.reached || undefined}
						className={cn(
							"h-full rounded-full transition-[width]",
							limit.reached ? "bg-status-error" : "bg-foreground",
						)}
						style={{
							width: `${Math.min(100, Math.max(0, limit.pct))}%`,
						}}
					/>
				</div>
			</div>
		</div>
	);
}

export function ProviderUsageReadout({
	provider,
	view,
}: {
	provider: Provider;
	view: Pick<ProviderUsageView, "limits" | "metrics" | "notices">;
}) {
	const { limits, metrics, notices } = view;
	return (
		<>
			{limits.map((limit) => (
				<Limit key={limit.id} provider={provider} limit={limit} />
			))}
			{limits.length > 0 && <UsageDivider />}
			{metrics.map((metric) => (
				<Metric key={metric.label} {...metric} />
			))}
			<UsageDivider />
			<div
				className={cn(
					"flex flex-col justify-center gap-1 px-2 py-2 text-xs leading-[18px] text-muted-foreground",
					limits.length > 0
						? "min-h-usage-popover-notice-collected"
						: "min-h-usage-popover-notice-empty",
				)}
			>
				{notices.map((notice) => (
					<p key={notice}>{notice}</p>
				))}
			</div>
		</>
	);
}
