/**
 * Settings → Mobile → Servers (#2247): each server with a Dure backend and the
 * phones paired with it. Such a phone reaches the server without this computer.
 * What a row says and offers is decided in `serverPhones.ts`.
 */

import { Server } from "lucide-react";
import { useEffect, useRef } from "react";
import { KeepWhole } from "@/components/common/KeepWhole";
import { FailureLine } from "@/components/common/FailureLine";
import { DeviceRow } from "@/components/settings/PairedDeviceList";
import type {
	ServerPhonesRow,
	useServerPhones,
} from "@/components/settings/useServerPhones";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { saidGone } from "@/lib/platform/backendStatus";
import {
	type PhoneServer,
	phonesOf,
	refusalDetails,
	serverRowCopy,
} from "@/lib/settings/serverPhones";

export function ServerPhones({
	servers: { rows, retry, remove },
	onPair,
	onShowBackend,
}: {
	servers: ReturnType<typeof useServerPhones>;
	/** Absent where no phone can be paired now. */
	onPair: ((server: PhoneServer) => void) | undefined;
	/** Open the server's row in Settings → Servers, where that can be done. */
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
	onPair,
	onRetry,
	onShowBackend,
	onRemove,
}: {
	row: ServerPhonesRow;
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
			label: t("settings.mobile.servers.showInBackends", { page: t("settings.nav.servers") }),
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
						<li key={device.device_id} className="flex items-center gap-3">
							<DeviceRow
								device={device}
								server={server}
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

type ServerPhone = ReturnType<typeof phonesOf>[number];
