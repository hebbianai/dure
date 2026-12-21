import { ArrowUpRight } from "lucide-react";
import { SshFailure } from "@/components/ssh/SshRefusalNotice";
import {
	type RemotePortActionError,
	useRemotePorts,
} from "@/components/ssh/useRemotePorts";
import { Button } from "@/components/ui/button";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { ErrorText } from "@/components/ui/error-text";
import { RefreshButton } from "@/components/ui/refresh-button";
import { t } from "@/lib/i18n";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import {
	failureWords,
	forwardedAddress,
	forwardedUrl,
	forwardMoved,
	type RemotePortRow,
	remotePortFailureKey,
} from "@/lib/ssh/remotePorts";
import { cn } from "@/lib/utils";
import type { SshHostConfig } from "@/types";

/** A Host's Ports: what its user's processes listen on there, and this
 *  computer's forwards to them. */
export function RemotePortsDialog({
	host,
	onClose,
}: {
	host: SshHostConfig;
	onClose: () => void;
}) {
	const ports = useRemotePorts(host.id);
	const { listing } = ports;
	return (
		<Dialog open onOpenChange={(open) => !open && onClose()}>
			<DialogContent className="sm:max-w-md">
				<DialogHeader>
					<DialogTitle>{t("ssh.ports.title", { name: host.name })}</DialogTitle>
					<DialogDescription>{t("ssh.ports.description")}</DialogDescription>
				</DialogHeader>
				{/* Beside the dialog's close button, in the same corner. */}
				<RefreshButton
					className="absolute top-2.5 right-10"
					busy={ports.refreshing}
					disabled={ports.refreshing}
					onClick={() => void ports.refresh()}
				/>
				{listing.status === "loading" && (
					<p className="text-xs text-muted-foreground" role="status">
						{t("ssh.ports.loading")}
					</p>
				)}
				{listing.status === "failed" && (
					<SshFailure
						error={listing.error}
						hostId={host.id}
						onRetry={() => void ports.refresh()}
						busy={ports.refreshing}
						leaveDialog={onClose}
						className="max-w-none"
					>
						<ErrorText className="break-words">
							{t("ssh.ports.listFailed", {
								message: failureWords(listing.error),
							})}
						</ErrorText>
					</SshFailure>
				)}
				{listing.status === "ready" && ports.rows.length === 0 && (
					<p className="text-xs text-muted-foreground" role="status">
						{t("ssh.ports.empty")}
					</p>
				)}
				{ports.rows.length > 0 && (
					<ul className="-mx-2 max-h-[60vh] overflow-y-auto px-2">
						{ports.rows.map((row) => (
							<PortRow
								key={row.port}
								row={row}
								// Only a listing that was read says a port stopped.
								stopped={listing.status === "ready" && !row.listening}
								busy={ports.busy.has(row.port)}
								actionError={ports.actionErrors.get(row.port)}
								onForward={() => void ports.forward(row)}
								onStop={() => void ports.stop(row)}
							/>
						))}
					</ul>
				)}
			</DialogContent>
		</Dialog>
	);
}

function PortRow({
	row,
	stopped,
	busy,
	actionError,
	onForward,
	onStop,
}: {
	row: RemotePortRow;
	stopped: boolean;
	busy: boolean;
	actionError: RemotePortActionError | undefined;
	onForward: () => void;
	onStop: () => void;
}) {
	const { forward } = row;
	const failure = forward?.failure;
	return (
		<li className="py-1" data-remote-port={row.port}>
			<div className="flex min-h-7 items-center gap-3">
				<span className="w-12 shrink-0 font-mono text-xs tabular-nums text-foreground">
					{row.port}
				</span>
				{/* A process name may be cut; the port's state is always whole. */}
				<span
					className={cn(
						"min-w-0 flex-1 text-xs text-muted-foreground",
						stopped ? "break-words" : "truncate",
					)}
				>
					{stopped ? t("ssh.ports.notListening") : row.processName}
				</span>
				{forward && (
					<Button
						variant="ghost"
						size="xs"
						className="font-mono font-normal"
						title={
							forwardMoved(forward)
								? t("ssh.ports.openMoved", {
										port: row.port,
										address: forwardedAddress(forward),
									})
								: t("ssh.ports.open", { address: forwardedAddress(forward) })
						}
						onClick={() => void openExternalUrl(forwardedUrl(forward))}
					>
						{forwardMoved(forward) && <span aria-hidden>→</span>}
						{forwardedAddress(forward)}
						<ArrowUpRight data-icon="inline-end" />
					</Button>
				)}
				{/* One action column: Forward and Stop are one size, the wider
				    label's, so their right edges line up from row to row. */}
				<Button
					variant={forward ? "ghost" : "outline"}
					size="xs"
					disabled={busy}
					aria-label={t(
						forward ? "ssh.ports.stopPort" : "ssh.ports.forwardPort",
						{
							port: row.port,
						},
					)}
					onClick={forward ? onStop : onForward}
				>
					<span className="grid">
						{[
							t(forward ? "ssh.ports.stop" : "ssh.ports.forward"),
							t(forward ? "ssh.ports.forward" : "ssh.ports.stop"),
						].map((label, index) => (
							<span
								key={index}
								aria-hidden={index > 0 || undefined}
								className={cn(
									"col-start-1 row-start-1",
									index > 0 && "invisible",
								)}
							>
								{label}
							</span>
						))}
					</span>
				</Button>
			</div>
			<ErrorText className="pl-15 text-[11px] break-words">
				{actionError
					? t(actionError.key, {
							message: failureWords(actionError.message),
						})
					: failure &&
						t(remotePortFailureKey(failure.code), {
							port: row.port,
							message: failure.message,
						})}
			</ErrorText>
		</li>
	);
}
