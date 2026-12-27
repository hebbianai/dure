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
import { askAboutPhone, type PhoneToAllow } from "@/lib/settings/settingsBus";
import { formatMoment } from "@/lib/ui/moment";
import { formatRelativeAge } from "@/lib/ui/relativeAge";
import { cn } from "@/lib/utils";
import { isMainWindow } from "@/lib/workspace/window/windows";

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

/** The person has not allowed the phone to answer for them. The button only
 *  brings up the main window's card, which asks and writes the answer. */
function AnswersWaiting({ phone }: { phone: PhoneToAllow }) {
	return (
		<span className="flex flex-wrap items-baseline gap-x-2 text-xs text-status-warn">
			{t("settings.mobile.answers.waiting")}
			{isMainWindow() && (
				<button
					type="button"
					onClick={() => askAboutPhone(phone)}
					className="text-foreground underline underline-offset-4"
				>
					{t("settings.mobile.answers.ask")}
				</button>
			)}
		</span>
	);
}

/** One paired phone, wherever it is paired: this computer's list, or a
 *  server's (#2247). */
export function DeviceRow({
	device,
	server,
	remove,
	removing,
}: {
	device: PairedDevice;
	/** The server it is paired with, where that isn't this computer. */
	server?: PhoneToAllow["server"];
	/** What Remove does, and its name where a page has several lists. Absent
	 *  where the phone can't be removed now. */
	remove: { run: () => void; label?: string } | undefined;
	/** The phone that is being removed, if any: no other goes meanwhile. */
	removing: string | undefined;
}) {
	return (
		<>
			<Smartphone className="size-4 shrink-0 text-muted-foreground" />
			{/* A long id is no help where a name will do (#1351), so it stays
			    only in the Remove call. */}
			<span className="flex min-w-0 flex-1 flex-col gap-0.5">
				{/* Where both don't fit, the time goes under the whole name. */}
				<span className="flex min-w-0 flex-wrap items-baseline gap-x-2">
					<span className="min-w-0 text-sm font-medium break-words text-foreground">
						{device.label}
					</span>
					{device.redeemed && <RedeemedAt redeemed={device.redeemed} />}
				</span>
				<DeviceAlerts alerts={device.alerts} />
				{device.answers_allowed === false && (
					<AnswersWaiting phone={server ? { ...device, server } : device} />
				)}
			</span>
			{remove && (
				<button
					type="button"
					onClick={remove.run}
					aria-label={remove.label}
					disabled={removing !== undefined}
					className="shrink-0 text-xs text-muted-foreground underline-offset-4 hover:underline disabled:opacity-50 disabled:hover:no-underline"
				>
					{removing === device.device_id
						? t("settings.mobile.devices.revoking")
						: t("settings.mobile.devices.revoke")}
				</button>
			)}
		</>
	);
}

/** 등록된 기기. 한 줄에 하나, 마지막 줄만 아래 테두리가 없다. */
export function DeviceList({
	devices,
	onAdd,
	pairingServers,
	onRevoke,
	revoking,
}: {
	devices: readonly PairedDevice[];
	onAdd: (() => void) | undefined;
	pairingServers?: React.ReactNode;
	onRevoke: (device: PairedDevice) => void;
	revoking: string | undefined;
}) {
	const add = (
		<Button variant="outline" disabled={!onAdd} onClick={onAdd}>
			<Plus data-icon="inline-start" />
			{t("settings.mobile.devices.add")}
		</Button>
	);
	return (
		<>
			<div className="flex items-center justify-between pt-6">
				<h3 className="text-sm font-medium text-foreground">
					{t("settings.mobile.devices.title")}
				</h3>
				{!pairingServers && add}
			</div>
			<ul className="flex list-none flex-col rounded-xl border border-border">
				{devices.map((device) => (
					<li
						key={device.device_id}
						className="flex items-center gap-3 border-b border-border px-4 py-3.5 last:border-b-0"
					>
						<DeviceRow
							device={device}
							remove={{ run: () => onRevoke(device) }}
							removing={revoking}
						/>
					</li>
				))}
			</ul>
			{pairingServers && (
				<div className="flex min-w-0 flex-col items-start gap-4">
					{pairingServers}
					{add}
				</div>
			)}
		</>
	);
}
