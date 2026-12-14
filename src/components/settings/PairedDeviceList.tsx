/**
 * Settings → Mobile: the phones paired with this computer, each with what
 * becomes of its alerts (#660). The rule for that line is
 * `deviceAlertLine`; this file only draws it.
 */

import { Plus, Smartphone } from "lucide-react";
import { useClockValue } from "@/components/spaces/useNowTick";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import type { PairedDevice } from "@/lib/ipc";
import { deviceAlertLine } from "@/lib/settings/mobilePairing";
import { formatMoment } from "@/lib/ui/moment";
import { formatRelativeAge } from "@/lib/ui/relativeAge";
import { cn } from "@/lib/utils";

/** When a phone used its one-time code. Phones give themselves the same name,
 *  so this is what tells two of them, or a stranger's, apart. */
function RedeemedAt({ redeemed }: { redeemed: NonNullable<PairedDevice["redeemed"]> }) {
	const age = useClockValue((nowMs) => formatRelativeAge(redeemed.at_ms, nowMs));
	return (
		<span className="shrink-0 text-xs text-muted-foreground">
			{redeemed.connected
				? t("settings.mobile.devices.paired", { age })
				: t("settings.mobile.devices.neverConnected", { age })}
		</span>
	);
}

const RENEWAL_DATE: Intl.DateTimeFormatOptions = { month: "short", day: "numeric" };
const HOUR_MS = 60 * 60 * 1000;

/** Whether a phone gets alerts, and what to do on it when it does not. */
function DeviceAlerts({ alerts }: { alerts: PairedDevice["alerts"] }) {
	// The hour is fine enough for a window of days, and re-renders the row
	// once an hour at most.
	const hour = useClockValue((nowMs) => Math.floor(nowMs / HOUR_MS));
	const line = deviceAlertLine(alerts, (hour * HOUR_MS) / 1000, (unixSeconds) =>
		formatMoment("renewal", RENEWAL_DATE, unixSeconds * 1000),
	);
	if (!line) return null;
	return (
		<span
			className={cn(
				"text-xs",
				line.attention ? "text-status-warn" : "text-muted-foreground",
			)}
		>
			{line.parts.map((part) => t(part.id, part.values)).join(" · ")}
		</span>
	);
}

/** 등록된 기기. 한 줄에 하나, 마지막 줄만 아래 테두리가 없다. */
export function DeviceList({
	devices,
	onAdd,
	onRevoke,
	revoking,
}: {
	devices: readonly PairedDevice[];
	onAdd: () => void;
	onRevoke: (deviceId: string) => void;
	revoking: string | undefined;
}) {
	return (
		<>
			<div className="flex items-center justify-between pt-6">
				<h3 className="text-sm font-medium text-foreground">
					{t("settings.mobile.devices.title")}
				</h3>
				<Button variant="outline" onClick={onAdd}>
					<Plus data-icon="inline-start" />
					{t("settings.mobile.devices.add")}
				</Button>
			</div>
			<ul className="flex list-none flex-col rounded-xl border border-border">
				{devices.map((device) => (
					<li
						key={device.device_id}
						className="flex items-center gap-3 border-b border-border px-4 py-3.5 last:border-b-0"
					>
						<Smartphone className="size-4 shrink-0 text-muted-foreground" />
						{/* A long id is no help where a name will do (#1351), so it stays
						    only in the Remove call. */}
						<span className="flex min-w-0 flex-1 flex-col gap-0.5">
							<span className="flex min-w-0 items-baseline gap-2">
								<span className="truncate text-sm font-medium text-foreground">
									{device.label}
								</span>
								{device.redeemed && <RedeemedAt redeemed={device.redeemed} />}
							</span>
							<DeviceAlerts alerts={device.alerts} />
						</span>
						<button
							type="button"
							onClick={() => onRevoke(device.device_id)}
							disabled={revoking !== undefined}
							className="shrink-0 text-xs text-muted-foreground underline-offset-4 hover:underline disabled:opacity-50 disabled:hover:no-underline"
						>
							{revoking === device.device_id
								? t("settings.mobile.devices.revoking")
								: t("settings.mobile.devices.revoke")}
						</button>
					</li>
				))}
			</ul>
		</>
	);
}
