/**
 * Settings → Mobile → Servers (#2247): each server with a Dure backend and the
 * phones paired with it. Such a phone reaches the server without this computer.
 * What a row says and offers is decided in `serverPhones.ts`.
 */

import { Server, X } from "lucide-react";
import { useEffect, useRef } from "react";
import { KeepWhole } from "@/components/common/KeepWhole";
import { FailureLine } from "@/components/settings/FailureLine";
import { DeviceRow } from "@/components/settings/PairedDeviceList";
import type {
	ServerPhonesRow,
	useServerPhones,
} from "@/components/settings/useServerPhones";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/icon-button";
import { t } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { saidGone } from "@/lib/platform/backendStatus";
import {
	type PhoneServer,
	phoneMatch,
	phoneMatchCopy,
	phonesOf,
	refusalDetails,
	serverRowCopy,
	type ThisComputer,
	type UnmatchedOn,
} from "@/lib/settings/serverPhones";

export function ServerPhones({
	servers: { rows, retry, remove },
	here,
	onPair,
	onShowBackend,
}: {
	servers: ReturnType<typeof useServerPhones>;
	/** Absent while this computer's own phones aren't known. */
	here: ThisComputer | undefined;
	/** Absent where no phone can be paired now. */
	onPair: ((server: PhoneServer) => void) | undefined;
	/** Open the server's row in Settings → Backends, where that can be done. */
	onShowBackend?: (profileId: string) => void;
}) {
	if (rows.length === 0) return null;
	return (
		<section className="flex flex-col gap-4 pt-6">
			<div className="flex flex-col gap-1">
				<h3 className="text-sm font-medium text-foreground">
					{t("settings.mobile.servers.title")}
				</h3>
				<p className="text-xs text-muted-foreground">
					{t("settings.mobile.servers.desc")}
				</p>
			</div>
			<ul className="flex list-none flex-col rounded-xl border border-border">
				{rows.map((row) => (
					<ServerRow
						key={row.server.profileId}
						row={row}
						here={here}
						onPair={onPair && (() => onPair(row.server))}
						onRetry={() => retry(row.server.profileId)}
						onShowBackend={onShowBackend && (() => onShowBackend(row.server.profileId))}
						onRemove={(device) => void remove(row.server.profileId, device)}
					/>
				))}
			</ul>
		</section>
	);
}

function ServerRow({
	row: { server, read, removing, unconfirmed },
	here,
	onPair,
	onRetry,
	onShowBackend,
	onRemove,
}: {
	row: ServerPhonesRow;
	here: ThisComputer | undefined;
	onPair: (() => void) | undefined;
	onRetry: () => void;
	onShowBackend: (() => void) | undefined;
	onRemove: (device: ServerPhone) => void;
}) {
	const { name } = server;
	const gone = useBackendCompatibilityStore(saidGone(server.profileId));
	const copy = serverRowCopy(read, gone);
	// Dure is there again: what was read before doesn't hold.
	const wasGone = useRef(gone);
	useEffect(() => {
		if (wasGone.current && !gone) onRetry();
		wasGone.current = gone;
	}, [gone, onRetry]);
	const offers = {
		pair: onPair && { label: t("settings.mobile.servers.pairAction"), run: onPair },
		retry: { label: t("common.retry"), run: onRetry },
		showInBackends: onShowBackend && {
			label: t("settings.mobile.servers.showInBackends"),
			run: onShowBackend,
		},
	};
	const offer = copy.offer && offers[copy.offer];
	const phones = phonesOf(read);
	return (
		<li className="flex flex-col gap-3 border-b border-border px-4 py-3.5 last:border-b-0">
			<div className="flex flex-wrap items-center gap-x-3 gap-y-2">
				<Server className="size-4 shrink-0 text-muted-foreground" />
				<span className="flex min-w-0 flex-1 flex-col gap-0.5">
					<span className="text-sm font-medium break-words text-foreground">{name}</span>
					{copy.id &&
						(copy.failed && read.kind === "failed" ? (
							<FailureLine text={t(copy.id)} details={refusalDetails(read.cause)} />
						) : (
							<span className="text-xs text-muted-foreground">{t(copy.id)}</span>
						))}
				</span>
				{offer && (
					<Button
						variant="outline"
						size="sm"
						aria-label={`${offer.label}: ${name}`}
						onClick={offer.run}
					>
						{offer.label}
					</Button>
				)}
			</div>
			{phones.length > 0 && (
				<ul
					aria-label={t("settings.mobile.servers.phonesOf", { name })}
					className="flex list-none flex-col gap-3 pl-7"
				>
					{phones.map((device) => (
						<li
							key={device.device_id}
							id={phoneRowId(server, device)}
							tabIndex={-1}
							className="flex items-center gap-3 rounded-sm"
						>
							<DeviceRow
								device={device}
								note={here && matchNote(device, server, here)}
								// A server that can't be reached can't remove one either.
								remove={
									read.kind === "read"
										? {
												run: () => onRemove(device),
												label: t("settings.mobile.servers.removePhone", {
													phone: device.label,
													name,
												}),
											}
										: undefined
								}
								removing={removing}
							/>
						</li>
					))}
				</ul>
			)}
			{unconfirmed && (
				<div role="alert" className="pl-7">
					<FailureLine
						text={
							<KeepWhole
								text={t("settings.mobile.servers.removeFailed", {
									phone: unconfirmed.device.label,
									name,
								})}
								name={name}
							/>
						}
						details={refusalDetails(unconfirmed.cause)}
					/>
				</div>
			)}
		</li>
	);
}

/** Whether a phone confirmed which one it is, where it didn't. */
function matchNote(device: ServerPhone, server: PhoneServer, here: ThisComputer) {
	const copy = phoneMatchCopy(phoneMatch(device, server, here));
	return copy && { text: t(copy.id, copy.values), attention: copy.attention };
}

const phoneRowId = ({ profileId }: PhoneServer, { device_id }: ServerPhone) =>
	`server-phone-${profileId}-${device_id}`;

/** The phones on each server that could be one the person just removed, with the
 * way to their rows (#2247). A server's sentence ends by itself with the last of
 * them, or when the person closes it: the rows go on saying it. */
export function UnmatchedPhones({
	servers,
	onClose,
}: {
	servers: readonly UnmatchedOn[];
	onClose: (server: PhoneServer) => void;
}) {
	// There before it says something, so that it's read out when it does.
	return (
		<div role="status">
			{servers.length > 0 && (
				<ul className="flex list-none flex-col gap-3 pt-6">
					{servers.map(({ server, phones }) => {
						const { name } = server;
						const sentence = phones.length === 1 ? "unmatched" : "unmatchedSeveral";
						return (
							<li
								key={server.profileId}
								className="flex flex-wrap items-center gap-x-3 gap-y-2"
							>
								<span className="min-w-0 flex-1 basis-60 text-xs break-words text-status-warn">
									<KeepWhole
										text={t(`settings.mobile.servers.${sentence}`, {
											name,
											phone: phones.map(({ label }) => label).join(", "),
										})}
										name={name}
									/>
								</span>
								<Button
									variant="outline"
									size="sm"
									aria-label={t("settings.mobile.servers.showPhones", { name })}
									onClick={() => {
										const row = document.getElementById(phoneRowId(server, phones[0]));
										row?.scrollIntoView({ block: "center" });
										// So the keyboard goes on from there.
										row?.focus({ preventScroll: true });
									}}
								>
									{t("settings.mobile.servers.show")}
								</Button>
								<IconButton
									title={`${t("common.close")}: ${name}`}
									showTooltip={false}
									onClick={() => onClose(server)}
								>
									<X aria-hidden="true" />
								</IconButton>
							</li>
						);
					})}
				</ul>
			)}
		</div>
	);
}

type ServerPhone = ReturnType<typeof phonesOf>[number];
