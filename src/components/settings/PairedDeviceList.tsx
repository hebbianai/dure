/**
 * Settings → Mobile: the phones paired with this computer.
 * deviceAlertLine and deviceAccessLine choose each phone's advice.
 */

import { useCallback, useEffect, useId, useRef, useState } from "react";
import { HostNameText } from "@/components/ssh/HostNameText";
import { Switch } from "@/components/ui/switch";
import { Plus, Smartphone } from "lucide-react";
import { useClockValue } from "@/components/spaces/useNowTick";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import {
	type AccessOutcome,
	type PairedDevice,
	type PhoneAccess,
	type PhoneAccessList,
	mobilePairingAccess,
	mobilePairingSetAccess,
	onMobilePairingAccess,
} from "@/lib/ipc";
import type { SshHostConfig } from "@/types";
import { deviceAccessLine, deviceAlertLine, pairingNeedsUpdate, pairingServerLabels } from "@/lib/settings/mobilePairing";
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

type Listing = PhoneAccessList | "update" | "failed";

/** Read all phone records together. A late read cannot undo a newer one. */
function useAccess(
	hosts: readonly SshHostConfig[] | undefined,
	devices: readonly PairedDevice[],
	reload?: () => void,
) {
	const [listing, setListing] = useState<Listing>();
	const latest = useRef(0);
	const read = useCallback(async () => {
		const question = ++latest.current;
		try {
			const records = await mobilePairingAccess();
			if (question === latest.current) setListing(Array.isArray(records) ? { devices: records } : records);
		} catch (cause) {
			if (question === latest.current) setListing(pairingNeedsUpdate(String(cause)) ? "update" : "failed");
		}
	}, []);
	useEffect(() => {
		if (!hosts?.length) return;
		const unlisten = onMobilePairingAccess((phonesChanged) => {
			if (phonesChanged && reload) return reload();
			return read();
		});
		void read();
		return () => {
			latest.current++;
			void unlisten.then((stop) => stop());
		};
	}, [read, hosts, devices, reload]);
	return { listing, read };
}

function AccessRow({
	deviceId,
	server,
	access,
	conflict,
	keyRecorded,
	disabled,
	read,
}: {
	deviceId: string;
	server: ReturnType<typeof pairingServerLabels>[number];
	access: PhoneAccess["hosts"][number];
	conflict: boolean;
	keyRecorded: boolean;
	disabled: boolean;
	read: () => Promise<void>;
}) {
	const status = useId();
	const toggle = useRef<HTMLButtonElement>(null);
	const [pending, setPending] = useState<boolean>();
	const [reply, setReply] = useState<{
		enabled: boolean;
		outcome: AccessOutcome | "failed" | "update";
	}>();
	const running = pending !== undefined || access.grant === "adding";
	const change = async (enabled: boolean) => {
		if (disabled || running || (conflict && enabled)) return;
		// The action links disappear during the request. Keep keyboard
		// focus on the persistent control without stealing it on completion.
		toggle.current?.focus({ preventScroll: true });
		setPending(enabled);
		setReply(undefined);
		try {
			const result = await mobilePairingSetAccess(deviceId, server.id, enabled);
			await read();
			setReply({ enabled, outcome: result });
		} catch (cause) {
			setReply({ enabled, outcome: pairingNeedsUpdate(String(cause)) ? "update" : "failed" });
		} finally {
			setPending(undefined);
		}
	};
	const { installed, unmanaged, unconfirmed } = access;
	// Another window can finish a failed request. A retry must never
	// become the opposite change when the registry refreshes.
	const grant = access.grant;
	const settled = reply?.outcome === "keyPending" && keyRecorded;
	const changeResult = (settled ? undefined : reply) ?? (grant && grant !== "adding" ? { enabled: true, outcome: grant } : undefined);
	const outcome = unconfirmed || changeResult?.enabled !== installed || changeResult?.outcome === "connectionsPending"
		? changeResult?.outcome : undefined;
	const uncertain = outcome === "unreachable" || outcome === "failed";
	// A key that may be on the server counts as one that is: the phone may get in.
	const doubt = unconfirmed || (uncertain && changeResult?.enabled === true);
	const on = installed || doubt;
	const byHand = on && (unmanaged || outcome === "unmanaged");
	const outdated = outcome === "updateRequired";
	// The switch can't change these. What can is done on the server, so the
	// row offers to look again.
	const stuck = byHand || outdated;
	// The server would refuse every further try: only a new pairing helps.
	const refused = outcome === "identityChanged";
	const again = changeResult?.enabled ?? !installed;
	// Remove already tries a removal again; only an unfinished On needs both.
	const removable = doubt && !stuck && !refused;
	const retry = !refused && !(conflict && again)
		&& (stuck || ((unconfirmed || uncertain || outcome === "notSent" || outcome === "keyPending") && !(removable && !again)));
	let message: string | undefined;
	if (running) message = undefined;
	else if (outcome === "removing") message = t("settings.mobile.devices.revoking");
	else if (outcome === "keyPending") message = t("settings.mobile.access.keyPending");
	else if (outcome === "keyConflict" && !conflict) message = t("settings.mobile.access.keyConflict");
	else if (outcome === "update") message = t("settings.mobile.pair.updateRuntime");
	else if (outdated) message = t("settings.mobile.access.updateServer");
	else if (outcome === "failed") message = t("settings.mobile.access.failed");
	else if (outcome === "identityChanged") message = t("settings.mobile.access.identityChanged");
	else if (outcome === "notSent") message = t("settings.mobile.access.notSent");
	else if (outcome === "unreachable" && changeResult?.enabled) message = t("settings.mobile.access.unconfirmed");
	else if (unconfirmed) message = t("settings.mobile.access.mayRemain");
	else if (outcome === "unreachable") message = t("settings.mobile.access.unreachable");
	else {
		const said = [
			byHand && "settings.mobile.access.unmanaged",
			outcome === "connectionsPending" && changeResult?.enabled === installed && (installed
				? "settings.mobile.access.earlierRights"
				: "settings.mobile.access.connections"),
		] as const;
		message = said.flatMap((key) => (key ? [t(key)] : [])).join(" ") || undefined;
	}
	const action = "h-6 px-0";

	return (
		<li className="flex items-start gap-4 py-2 text-sm">
			<div className="min-w-0 flex-1">
				<HostNameText text={server.name} />
				{server.account && <> <HostNameText text={server.account} className="text-muted-foreground" /></>}
				{message && (
					<div className="flex flex-wrap items-center gap-x-3 text-xs text-status-warn">
						<span role="status" id={status}>{message}</span>
						{(removable || retry) && (
							<span className="flex gap-x-3">
								{removable && (
									<Button variant="link" size="xs" className={action} disabled={disabled} onClick={() => void change(false)}>
										{t("settings.mobile.access.remove")}
									</Button>
								)}
								{retry && (
									<Button variant="link" size="xs" className={action} disabled={disabled} onClick={() => void change(again)}>
										{t("common.retry")}
									</Button>
								)}
							</span>
						)}
					</div>
				)}
			</div>
			{running && (
				<span role="status" id={status} className="shrink-0 text-xs leading-5 text-muted-foreground">
					{t(pending === false ? "settings.mobile.access.removing" : "settings.mobile.access.adding")}
				</span>
			)}
			<Switch
				ref={toggle}
				className={cn("mt-0.5 aria-disabled:cursor-not-allowed", stuck && !running && "opacity-50")}
				checked={on}
				aria-label={server.label}
				aria-describedby={message || running ? status : undefined}
				disabled={disabled}
				aria-disabled={disabled || running || stuck || (conflict && !on)}
				aria-busy={running}
				onCheckedChange={(enabled) => {
					if (!stuck) void change(enabled);
				}}
			/>
		</li>
	);
}

/** 등록된 기기. 한 줄에 하나, 마지막 줄만 아래 테두리가 없다. */
export function DeviceList({
	devices,
	hosts,
	reload,
	onShowUpdates,
	onAdd,
	adding,
	onRevoke,
	revoking,
}: {
	devices: readonly PairedDevice[];
	hosts?: readonly SshHostConfig[];
	reload?: () => void;
	onShowUpdates?: () => void;
	onAdd: () => void;
	adding?: boolean;
	onRevoke: (device: PairedDevice) => void;
	revoking: string | undefined;
}) {
	const { listing, read } = useAccess(hosts, devices, reload);
	const servers = pairingServerLabels(hosts ?? []);
	return (
		<>
			<div className="flex items-center justify-between pt-6">
				<h3 className="text-sm font-medium text-foreground">
					{t("settings.mobile.devices.title")}
				</h3>
				<Button variant="outline" onClick={onAdd} disabled={adding} aria-busy={adding}>
					<Plus data-icon="inline-start" />
					{t("settings.mobile.devices.add")}
				</Button>
			</div>
			{adding && <span role="status" className="text-sm">{t("settings.mobile.qr.building")}</span>}
			{servers.length > 0 && (listing === "update" || listing === "failed") && (
				<div role="alert" className="flex flex-wrap items-center gap-x-3 text-sm text-status-warn">
					{listing === "update" ? (
						<>
							{t("settings.mobile.pair.updateRuntime")}
							{onShowUpdates && <Button variant="link" className="px-0" onClick={onShowUpdates}>{t("settings.nav.storage")}</Button>}
						</>
					) : (
						<>
							{t("settings.mobile.access.readFailed")}
							<Button variant="link" className="px-0" onClick={read}>{t("common.retry")}</Button>
						</>
					)}
				</div>
			)}
			<ul className="flex list-none flex-col rounded-xl border border-border">
				{devices.map((device) => {
					const report = typeof listing === "object" ? listing : undefined;
					const phone = report?.devices.find(({ deviceId }) => deviceId === device.device_id);
					const records = phone?.hosts;
					const serverKeys = report?.serverKeys === undefined ? false : report.serverKeys;
					const line = deviceAccessLine(device, !!records, serverKeys, report?.inviting === device.device_id);
					return (
						<li key={device.device_id} className="border-b border-border px-4 py-3.5 last:border-b-0">
							<div className="flex items-center gap-3">
								<DeviceRow device={device} remove={{ run: () => onRevoke(device) }} removing={revoking} />
							</div>
							{report && servers.length > 0 && line && (
								<p className="mt-2 pl-7 text-xs text-muted-foreground">{t(line)}</p>
							)}
							{records && servers.length > 0 && (
								<p className="mt-2 pl-7 text-xs text-muted-foreground">{t("settings.mobile.pair.servers")}</p>
							)}
							{servers.length > 0 && records && (
								<ul className="pl-7" aria-label={device.label}>
									{servers.map((server) => {
										const access = records.find(({ id }) => id === server.id);
										return access && (
											<AccessRow
												key={server.id}
												deviceId={device.device_id}
												server={server}
												access={access}
												conflict={line === "settings.mobile.access.keyConflict"}
												keyRecorded={serverKeys === true && !phone?.keyPending}
												disabled={revoking !== undefined}
												read={read}
											/>
										);
									})}
								</ul>
							)}
						</li>
					);
				})}
			</ul>
		</>
	);
}
