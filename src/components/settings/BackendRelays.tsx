import { useState } from "react";
import {
	BackendConsentDialog,
	refusalText,
} from "@/components/settings/BackendConsentDialog";
import type { ClientLinkConsentsRead } from "@/components/settings/BackendMessages";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { Segmented } from "@/components/ui/segmented";
import { SelectField, SelectOption } from "@/components/ui/select-field";
import { t } from "@/lib/i18n";
import {
	askClientLinkRelay,
	type ClientLinkConsentsV1,
	type ClientLinkRelayViewV1,
	putClientLinkRelay,
	removeClientLinkRelay,
} from "@/lib/ipc/dureClientLinkConsents";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import {
	type BackendRelayLine,
	type BackendRelayTarget,
	relayLinesOf,
	relayTargetsOf,
} from "@/lib/settings/backendRelays";
import { cn } from "@/lib/utils";

/** Past this many backends to choose from, a menu: pills would wrap. */
const MOST_PILLS = 4;

const keyOf = (relay: ClientLinkRelayViewV1) => `${relay.from}>${relay.to}`;

/** What a relay's line says, from the card's side: `there` is the card's
 * backend. */
function lineText({ relay, side, passes }: BackendRelayLine): string {
	if (!passes) {
		return t("settings.backends.relays.lapsed", {
			from: relay.from,
			to: relay.to,
		});
	}
	return side === "from"
		? t("settings.backends.relays.from", { to: relay.to })
		: t("settings.backends.relays.to", { from: relay.from });
}

/** A backend's lines about relays (#1799): agents on one remote backend
 * messaging agents on another, through this computer, one way. Each relay
 * shows on both backends' cards, turned off from either; a new one is
 * offered from the backend whose agents send, to another whose messages
 * are on. Nothing shows where this computer's backend passes no relays. */
export function BackendRelays({
	backend,
	backends,
	read,
	onChanged,
}: {
	backend: BackendStatus;
	backends: readonly BackendStatus[];
	read: ClientLinkConsentsRead;
	onChanged: () => Promise<void>;
}) {
	// The relay asked for: a new one from this backend, or one again.
	const [asking, setAsking] = useState<
		| { readonly kind: "new" }
		| { readonly kind: "again"; readonly relay: ClientLinkRelayViewV1 }
	>();
	const [removing, setRemoving] = useState<string>();
	const [error, setError] = useState<string>();
	const [notice, setNotice] = useState<string>();
	if (read.kind !== "read") return null;
	const { consents } = read;
	const lines = relayLinesOf(backend.profileId, consents);
	const targets = relayTargetsOf(backend.profileId, consents, backends);
	if (lines.length === 0 && targets.length === 0) return null;
	const hostOf = (profileId: string) =>
		backends.find((candidate) => candidate.profileId === profileId)?.remote
			?.host;
	const remove = async (relay: ClientLinkRelayViewV1) => {
		setRemoving(keyOf(relay));
		setError(undefined);
		setNotice(undefined);
		try {
			const { othersStopped } = await removeClientLinkRelay(
				relay.from,
				relay.to,
			);
			if (othersStopped) {
				setNotice(t("settings.backends.messages.othersStopped"));
			}
			await onChanged();
		} catch (failure) {
			setError(refusalText(failure));
			// A lost answer may hide a change: show what the backend holds.
			await onChanged().catch(() => undefined);
		} finally {
			setRemoving(undefined);
		}
	};
	const given = async ({ othersDropped }: { othersDropped: boolean }) => {
		setAsking(undefined);
		setError(undefined);
		setNotice(
			othersDropped ? t("settings.backends.messages.othersDropped") : undefined,
		);
		await onChanged();
	};
	const again =
		asking?.kind === "again"
			? (() => {
					const host = hostOf(asking.relay.to);
					return host ? { profileId: asking.relay.to, host } : undefined;
				})()
			: undefined;
	const from = asking?.kind === "again" ? asking.relay.from : backend.profileId;
	const fromRemote = backends.find(
		(candidate) => candidate.profileId === from,
	)?.remote;
	return (
		<div
			className="flex flex-col gap-1.5"
			data-backend-relays={backend.profileId}
		>
			{lines.map((line) => {
				const key = keyOf(line.relay);
				const busy = removing === key;
				return (
					<div
						key={`${line.side}:${key}`}
						className="flex items-center justify-between gap-3"
						data-backend-relay={`${line.side}:${line.passes ? "on" : "lapsed"}`}
					>
						<p
							className={cn(
								"min-w-0 break-words text-xs",
								line.passes ? "text-foreground" : "text-muted-foreground",
							)}
						>
							{lineText(line)}
						</p>
						<div className="flex shrink-0 gap-1.5">
							{line.canTurnOnAgain && (
								<Button
									size="sm"
									variant="outline"
									onClick={() =>
										setAsking({ kind: "again", relay: line.relay })
									}
								>
									{t("settings.backends.messages.turnOnAgain")}
								</Button>
							)}
							<Button
								size="sm"
								variant="ghost"
								disabled={busy}
								onClick={() => void remove(line.relay)}
							>
								{t(
									line.passes
										? busy
											? "settings.backends.messages.turningOff"
											: "settings.backends.messages.turnOff"
										: busy
											? "settings.backends.relays.removing"
											: "settings.backends.relays.remove",
								)}
							</Button>
						</div>
					</div>
				);
			})}
			{targets.length > 0 && (
				<div className="flex justify-end">
					<Button
						size="sm"
						variant="outline"
						onClick={() => setAsking({ kind: "new" })}
					>
						{t("settings.backends.relays.add")}
					</Button>
				</div>
			)}
			{error && <ErrorText>{error}</ErrorText>}
			{notice && (
				<p role="status" className="text-xs text-status-warn">
					{notice}
				</p>
			)}
			{asking && fromRemote && (asking.kind === "new" || again) && (
				<RelayDialog
					from={from}
					fromRemote={fromRemote}
					targets={again ? [again] : targets}
					asks={consents.asks}
					onClose={() => setAsking(undefined)}
					onRefresh={onChanged}
					onGiven={given}
				/>
			)}
		</div>
	);
}

/** Asks for a relay's consent from `from` to one of `targets`: chosen here
 * when there are several, named in the title when there is one. */
function RelayDialog({
	from,
	fromRemote,
	targets,
	asks,
	onClose,
	onRefresh,
	onGiven,
}: {
	from: string;
	/** Where `from`'s profile points: whoever runs there can relay too. */
	fromRemote: { readonly host: string; readonly user: string };
	targets: readonly BackendRelayTarget[];
	asks: ClientLinkConsentsV1["asks"];
	onClose: () => void;
	onRefresh: () => Promise<void>;
	onGiven: (recorded: { readonly othersDropped: boolean }) => Promise<void>;
}) {
	const [to, setTo] = useState(targets[0].profileId);
	const target =
		targets.find((candidate) => candidate.profileId === to) ?? targets[0];
	const label = t("settings.backends.relays.dialog.targetLabel");
	return (
		<BackendConsentDialog
			title={
				targets.length === 1
					? t("settings.backends.relays.dialog.titleTo", {
							from,
							to: target.profileId,
						})
					: t("settings.backends.relays.dialog.title", { from })
			}
			description={t("settings.backends.relays.dialog.description", {
				user: fromRemote.user,
				host: fromRemote.host,
			})}
			host={target.host}
			asks={asks}
			ask={() => askClientLinkRelay(from, target.profileId)}
			put={(typedHost) => putClientLinkRelay(from, target.profileId, typedHost)}
			onClose={onClose}
			onRefresh={onRefresh}
			onGiven={onGiven}
			choice={(busy) => (
				<div className="flex flex-col gap-1.5 text-xs text-muted-foreground">
					{targets.length > 1 && (
						<>
							<span aria-hidden>{label}</span>
							{targets.length > MOST_PILLS ? (
								<SelectField
									value={target.profileId}
									disabled={busy}
									onValueChange={setTo}
									aria-label={label}
									className="w-full"
									data-backend-relay-targets="menu"
								>
									{targets.map(({ profileId }) => (
										<SelectOption key={profileId} value={profileId}>
											{profileId}
										</SelectOption>
									))}
								</SelectField>
							) : (
								<div data-backend-relay-targets="pills">
									<Segmented<string>
										value={target.profileId}
										onChange={(value) => {
											if (!busy) setTo(value);
										}}
										variant="pills"
										className="w-full"
										aria-label={label}
										options={targets.map(({ profileId }) => ({
											value: profileId,
											label: profileId,
										}))}
									/>
								</div>
							)}
						</>
					)}
					{/* One way, and what arrives is untrusted text. */}
					<span data-backend-relay-direction>
						{t("settings.backends.relays.dialog.direction", {
							to: target.profileId,
						})}
					</span>
				</div>
			)}
		/>
	);
}
