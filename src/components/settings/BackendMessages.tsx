import { useCallback, useEffect, useRef, useState } from "react";
import { KeepWhole } from "@/components/common/KeepWhole";
import {
	BackendConsentDialog,
	refusalText,
} from "@/components/settings/BackendConsentDialog";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { Segmented } from "@/components/ui/segmented";
import { t } from "@/lib/i18n";
import {
	askClientLinkConsent,
	type ClientLinkConsentsV1,
	type ClientLinkConsentViewV1,
	type ClientLinkScope,
	type ClientLinkStateV1,
	clientLinkConsentsUnsupported,
	putClientLinkConsent,
	readClientLinkConsents,
	removeClientLinkConsent,
} from "@/lib/ipc/dureClientLinkConsents";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import { messagesOnFor } from "@/lib/settings/backendRelays";
import {
	forgetMessagesStopped,
	useStoppedMessagesStore,
} from "@/lib/settings/stoppedMessages";
import { momentLabel } from "@/lib/ui/moment";

/** How often the page reads the consents again while it is open, for the
 * links' counts. */
const REREAD_MS = 15_000;

/** What the page knows of the consents this computer's backend keeps. A
 * read that fails after one succeeded keeps what that one read. */
export type ClientLinkConsentsRead =
	| { readonly kind: "reading" }
	| { readonly kind: "unsupported" }
	| { readonly kind: "unreadable" }
	| { readonly kind: "read"; readonly consents: ClientLinkConsentsV1 };

/** The consents this computer's backend keeps, read while the page is open.
 * Only the latest read started counts: an earlier one that ends later
 * would show what a change since replaced. */
export function useClientLinkConsents(): {
	readonly read: ClientLinkConsentsRead;
	readonly reload: () => Promise<void>;
} {
	const [read, setRead] = useState<ClientLinkConsentsRead>({
		kind: "reading",
	});
	const mounted = useRef(true);
	const latest = useRef(0);
	const reload = useCallback(async () => {
		latest.current += 1;
		const started = latest.current;
		const current = () => mounted.current && started === latest.current;
		try {
			const consents = await readClientLinkConsents();
			if (!current()) return;
			setRead({ kind: "read", consents });
			if (consents.keyUsable)
				forgetMessagesStopped(
					consents.consents.flatMap(({ holds, profileId, alsoFor = [] }) =>
						holds ? [profileId, ...alsoFor] : [],
					),
				);
		} catch (error) {
			if (!current()) return;
			setRead((known) =>
				known.kind === "read"
					? known
					: {
							kind: clientLinkConsentsUnsupported(error)
								? "unsupported"
								: "unreadable",
						},
			);
		}
	}, []);
	useEffect(() => {
		mounted.current = true;
		void reload();
		const timer = setInterval(() => void reload(), REREAD_MS);
		return () => {
			mounted.current = false;
			clearInterval(timer);
		};
	}, [reload]);
	return { read, reload };
}

/** What a consent's link is doing, as `dure profiles messages` says it. */
function linkText(link: ClientLinkStateV1 | undefined): string {
	if (!link) return t("settings.backends.messages.link.notYet");
	if (link.phase === "parked" && link.loginDenied) {
		return t("settings.backends.messages.link.loginDenied");
	}
	const why = t(
		`settings.backends.messages.link.why.${link.lastFailure ?? "other"}`,
	);
	if (link.phase === "parked") {
		return t("settings.backends.messages.link.parked", { why });
	}
	if (link.phase === "retrying") {
		return t("settings.backends.messages.link.notLinked", { why });
	}
	if (link.phase !== "reading" || link.lastReadAtMs === null) {
		return t("settings.backends.messages.link.linking");
	}
	return t("settings.backends.messages.link.reading", {
		delivered: link.delivered,
		notDelivered: link.notDelivered,
		held: link.held,
	});
}

/** A backend's line about messages from its agents (#1799): whether they may
 * reach this computer's agents, and the control that turns it on or off. It
 * asks through the same backend operations as `dure profiles messages`, so
 * the backend alone decides how the person is asked. Two Hosts of one backend
 * have them on or off together, and each row names the other: a person
 * notices there when a server only claims to be the same one. */
export function BackendMessages({
	backend,
	read,
	nameOf,
	onChanged,
}: {
	backend: BackendStatus;
	read: ClientLinkConsentsRead;
	/** The name the row of another backend shows, by its profile. */
	nameOf: (profileId: string) => string;
	onChanged: () => Promise<void>;
}) {
	const [asking, setAsking] = useState(false);
	const [turningOff, setTurningOff] = useState(false);
	const [error, setError] = useState<string>();
	const stoppedWith = useStoppedMessagesStore(
		(state) => state.hosts[backend.profileId],
	);
	// What a change did to this backend's other consents.
	const [notice, setNotice] = useState<string>();
	if (read.kind === "reading") return null;
	if (read.kind !== "read") {
		return (
			<p
				className="text-xs text-muted-foreground"
				data-backend-messages={read.kind}
			>
				{t(`settings.backends.messages.${read.kind}`)}
			</p>
		);
	}
	const { consents } = read;
	const { remote } = backend;
	const consent = consents.consents.find(
		(candidate) => candidate.profileId === backend.profileId,
	);
	const turnOff = async () => {
		setTurningOff(true);
		setError(undefined);
		setNotice(undefined);
		try {
			const { othersStopped } = await removeClientLinkConsent(
				backend.profileId,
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
			setTurningOff(false);
		}
	};
	const { through, others } = messagesOnFor(backend.profileId, consents);
	const [holding] = through;
	const state = !holding
		? consent
			? "lapsed"
			: "off"
		: holding.profileId === backend.profileId
			? "on"
			: "through";
	return (
		<div className="flex flex-col gap-1.5" data-backend-messages={state}>
			<div className="flex items-start justify-between gap-3">
				<p className="flex min-w-0 flex-col gap-0.5 text-xs text-muted-foreground">
					<span className="text-foreground">
						{state === "through" ? (
							<HostLine
								line="onThrough"
								hosts={through.map(({ profileId }) => nameOf(profileId))}
							/>
						) : stoppedWith !== undefined && state === "off" ? (
							<HostLine line="stopped" hosts={[stoppedWith]} />
						) : (
							lineText(consent, consents.keyUsable)
						)}
					</span>
					{holding && state === "through" && (
						<>
							<span>{lineText(holding, consents.keyUsable)}</span>
							<span>
								<HostLine line="offTogether" hosts={others.map(nameOf)} />
								{/* With two that hold, removing one stops nothing. */}
								{through.length === 1 && (
									<>
										{" "}
										<HostLine
											line="stopWith"
											hosts={[nameOf(holding.profileId)]}
										/>
									</>
								)}
							</span>
						</>
					)}
					{consent && state === "on" && (
						<>
							<span>{givenText(consent)}</span>
							<span>{linkText(consent.link)}</span>
							{others.length > 0 && (
								<span>
									<HostLine line="alsoFor" hosts={others.map(nameOf)} />
								</span>
							)}
						</>
					)}
				</p>
				<div className="flex shrink-0 gap-1.5">
					{/* The person types the profile's host: without it, there
					    is nothing to ask. */}
					{(state === "off" || state === "lapsed") && remote && (
						<Button size="sm" variant="outline" onClick={() => setAsking(true)}>
							{t(
								state === "lapsed"
									? "settings.backends.messages.turnOnAgain"
									: "settings.backends.messages.turnOn",
							)}
						</Button>
					)}
					{state !== "off" && (
						<Button
							size="sm"
							variant="ghost"
							disabled={turningOff}
							onClick={() => void turnOff()}
						>
							{t(
								turningOff
									? "settings.backends.messages.turningOff"
									: "settings.backends.messages.turnOff",
							)}
						</Button>
					)}
				</div>
			</div>
			{error && <ErrorText>{error}</ErrorText>}
			{notice && (
				<p role="status" className="text-xs text-status-warn">
					{notice}
				</p>
			)}
			{asking && remote && (
				<TurnOnDialog
					profileId={backend.profileId}
					remote={remote}
					asks={consents.asks}
					nameOf={nameOf}
					onClose={() => setAsking(false)}
					onRefresh={onChanged}
					onGiven={async ({ othersDropped }) => {
						setAsking(false);
						setError(undefined);
						setNotice(
							othersDropped
								? t("settings.backends.messages.othersDropped")
								: undefined,
						);
						await onChanged();
					}}
				/>
			)}
		</div>
	);
}

/** A sentence that names other Hosts of the same backend. */
function HostLine({
	line,
	hosts,
}: {
	line: "onThrough" | "offTogether" | "stopWith" | "alsoFor" | "stopped";
	hosts: readonly string[];
}) {
	const host = hosts.join(", ");
	return (
		<KeepWhole
			text={t(`settings.backends.messages.${line}`, { host })}
			name={hosts.length === 1 ? host : undefined}
		/>
	);
}

function lineText(
	consent: ClientLinkConsentViewV1 | undefined,
	keyUsable: boolean,
): string {
	if (!consent) return t("settings.backends.messages.off");
	if (!keyUsable) return t("settings.backends.messages.lapsedKey");
	if (!consent.holds) {
		return t(
			`settings.backends.messages.lapsed.${consent.lapsed ?? "unknown"}`,
		);
	}
	return t(`settings.backends.messages.on.${consent.scope}`);
}

function givenText(consent: ClientLinkConsentViewV1): string {
	return t(`settings.backends.messages.given.${consent.grantedVia}`, {
		when: momentLabel(consent.grantedAtMs, Date.now()),
	});
}

/** Asks for a profile's consent, with the agents it opens up to. */
function TurnOnDialog({
	profileId,
	remote,
	asks,
	nameOf,
	onClose,
	onRefresh,
	onGiven,
}: {
	profileId: string;
	/** Where the profile points, as this app read it. */
	remote: { readonly host: string; readonly user: string };
	asks: ClientLinkConsentsV1["asks"];
	nameOf: (profileId: string) => string;
	onClose: () => void;
	onRefresh: () => Promise<void>;
	onGiven: (recorded: { readonly othersDropped: boolean }) => Promise<void>;
}) {
	const [scope, setScope] = useState<ClientLinkScope>("introduced");
	const { host, user } = remote;
	return (
		<BackendConsentDialog
			title={t("settings.backends.messages.dialog.title", {
				profile: profileId,
			})}
			description={t("settings.backends.messages.dialog.description", {
				user,
				host,
			})}
			host={host}
			asks={asks}
			nameOf={nameOf}
			ask={() => askClientLinkConsent(profileId, scope)}
			put={(typedHost) => putClientLinkConsent(profileId, scope, typedHost)}
			onClose={onClose}
			onRefresh={onRefresh}
			onGiven={onGiven}
			choice={(busy) => (
				<div className="flex flex-col gap-1.5 text-xs text-muted-foreground">
					<span aria-hidden>
						{t("settings.backends.messages.dialog.scopeLabel")}
					</span>
					<Segmented<ClientLinkScope>
						value={scope}
						onChange={(value) => {
							if (!busy) setScope(value);
						}}
						// One choice with a raised selected pill; the line below
						// says exactly which agents the selected one covers.
						variant="pills"
						className="w-full"
						aria-label={t("settings.backends.messages.dialog.scopeLabel")}
						options={[
							{
								value: "introduced",
								label: t("settings.backends.messages.scope.introduced"),
							},
							{
								value: "any",
								label: t("settings.backends.messages.scope.any"),
							},
						]}
					/>
					<span data-backend-messages-scope-detail>
						{t(`settings.backends.messages.scope.${scope}Detail`)}
					</span>
				</div>
			)}
		/>
	);
}
