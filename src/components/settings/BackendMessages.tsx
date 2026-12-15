import { useCallback, useEffect, useRef, useState } from "react";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import { Button } from "@/components/ui/button";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { ErrorText } from "@/components/ui/error-text";
import { Input } from "@/components/ui/input";
import { Segmented } from "@/components/ui/segmented";
import { t } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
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
	waitClientLinkConsent,
} from "@/lib/ipc/dureClientLinkConsents";
import type { BackendStatus } from "@/lib/platform/backendStatus";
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
			if (current()) setRead({ kind: "read", consents });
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

/** What each backend refusal says, by its code; anything else is generic. */
const REFUSALS: Readonly<Record<string, string>> = {
	client_link_consent_declined: "declined",
	client_link_consent_busy: "busy",
	client_link_consent_paused: "paused",
	client_link_consent_unavailable: "unavailable",
	client_link_consent_host_mismatch: "hostMismatch",
	client_link_profile_not_remote: "notRemote",
	client_link_profile_unavailable: "profileUnavailable",
	client_link_key_unavailable: "keyUnavailable",
	client_link_consents_dropped: "consentsDropped",
	client_link_store_failed: "store",
	backend_transport_operation_full_window_only: "window",
};

/** The answers after a prompt showed after which nothing can have
 * changed, as `dure profiles messages` reads them. */
const KNOWN_ENDINGS: ReadonlySet<string> = new Set([
	"client_link_consent_declined",
	"client_link_consent_unavailable",
	"client_link_store_failed",
	"client_link_key_unavailable",
	"client_link_consents_dropped",
]);

function codeOf(error: unknown): string | undefined {
	return error instanceof DureBackendRequestError ? error.code : undefined;
}

/** What a failure says. Only the backend's own refusal says nothing
 * changed; with its answer lost or unreadable, the change may have been
 * made, so the line is read again. */
function refusalText(error: unknown): string {
	if (!(error instanceof DureBackendRequestError)) {
		return t("settings.backends.messages.failed.transport");
	}
	if (error.failure.kind === "contract") {
		return t("settings.backends.messages.failed.invalid");
	}
	if (error.failure.kind !== "operation") {
		return t("settings.backends.messages.failed.transport");
	}
	return t(
		`settings.backends.messages.failed.${REFUSALS[error.code] ?? "other"}`,
	);
}

/** Why no prompt opened. A prompt the person or the system declined at
 * once did show, briefly; any other prompt on the screen is not this one. */
function beforeAnyPromptText(error: unknown): string {
	if (codeOf(error) === "client_link_consent_declined") {
		return t("settings.backends.messages.failed.closedAtOnce");
	}
	return `${refusalText(error)} ${t("settings.backends.messages.failed.noPrompt")}`;
}

/** What a consent's link is doing, as `dure profiles messages` says it. */
function linkText(link: ClientLinkStateV1 | undefined): string {
	if (!link) return t("settings.backends.messages.link.notYet");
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
 * the backend alone decides how the person is asked. */
export function BackendMessages({
	backend,
	read,
	onChanged,
}: {
	backend: BackendStatus;
	read: ClientLinkConsentsRead;
	onChanged: () => Promise<void>;
}) {
	const [asking, setAsking] = useState(false);
	const [turningOff, setTurningOff] = useState(false);
	const [error, setError] = useState<string>();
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
	const state = !consent
		? "off"
		: consent.holds && consents.keyUsable
			? "on"
			: "lapsed";
	return (
		<div className="flex flex-col gap-1.5" data-backend-messages={state}>
			<div className="flex items-start justify-between gap-3">
				<p className="flex min-w-0 flex-col gap-0.5 text-xs text-muted-foreground">
					<span className="text-foreground">
						{lineText(consent, consents.keyUsable)}
					</span>
					{consent && state === "on" && (
						<>
							<span>{givenText(consent)}</span>
							<span>{linkText(consent.link)}</span>
						</>
					)}
				</p>
				<div className="flex shrink-0 gap-1.5">
					{/* The person types the profile's host: without it, there
					    is nothing to ask. */}
					{state !== "on" && remote && (
						<Button size="sm" variant="outline" onClick={() => setAsking(true)}>
							{t(
								state === "lapsed"
									? "settings.backends.messages.turnOnAgain"
									: "settings.backends.messages.turnOn",
							)}
						</Button>
					)}
					{consent && (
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

type Step =
	| { readonly kind: "choose" }
	| { readonly kind: "opening" }
	| { readonly kind: "prompt"; readonly code: string }
	| { readonly kind: "giving" };

/** Asks the person, the way this computer's backend asks: at this Mac's
 * prompt, showing the code the backend chose for it, or with the host they
 * type, which the backend checks against the profile. */
function TurnOnDialog({
	profileId,
	remote,
	asks,
	onClose,
	onRefresh,
	onGiven,
}: {
	profileId: string;
	/** Where the profile points, as this app read it. */
	remote: { readonly host: string; readonly user: string };
	asks: ClientLinkConsentsV1["asks"];
	onClose: () => void;
	/** Reads the consents again, the dialog staying open. */
	onRefresh: () => Promise<void>;
	/** The consent was given: the dialog closes. */
	onGiven: (recorded: { readonly othersDropped: boolean }) => Promise<void>;
}) {
	const [scope, setScope] = useState<ClientLinkScope>("introduced");
	const [typed, setTyped] = useState("");
	const [step, setStep] = useState<Step>({ kind: "choose" });
	const [error, setError] = useState<string>();
	const { host, user } = remote;
	const busy = step.kind !== "choose";
	const askAtThePrompt = async () => {
		setError(undefined);
		setStep({ kind: "opening" });
		let asked: { askId: string; code: string };
		try {
			asked = await askClientLinkConsent(profileId, scope);
		} catch (failure) {
			setError(beforeAnyPromptText(failure));
			setStep({ kind: "choose" });
			return;
		}
		setStep({ kind: "prompt", code: asked.code });
		let given: { readonly othersDropped: boolean };
		try {
			given = await waitClientLinkConsent(asked.askId);
		} catch (failure) {
			const code = codeOf(failure);
			// Unless the backend said how the prompt ended, it may still be
			// open: confirming it still records the consent.
			setError(
				code && KNOWN_ENDINGS.has(code)
					? refusalText(failure)
					: t("settings.backends.messages.failed.outcomeUnknown", {
							code: asked.code,
						}),
			);
			setStep({ kind: "choose" });
			// The line behind the dialog shows what the store holds now.
			await onRefresh().catch(() => undefined);
			return;
		}
		await onGiven(given);
	};
	const giveWithTheHost = async () => {
		setError(undefined);
		// As the CLI does: the person types the host the profile points at.
		if (typed.trim() !== host) {
			setError(t("settings.backends.messages.failed.hostMismatch"));
			return;
		}
		setStep({ kind: "giving" });
		let given: { readonly othersDropped: boolean };
		try {
			given = await putClientLinkConsent(profileId, scope, typed.trim());
		} catch (failure) {
			setError(refusalText(failure));
			setStep({ kind: "choose" });
			// A lost answer may hide a change: show what the backend holds.
			await onRefresh().catch(() => undefined);
			return;
		}
		await onGiven(given);
	};
	return (
		<Dialog
			open
			// Open until the backend answers: while this Mac's prompt shows,
			// its code stays here, and how the prompt ended is said here.
			onOpenChange={(open) => {
				if (!open && !busy) onClose();
			}}
		>
			<DialogContent
				className="sm:max-w-md"
				showCloseButton={false}
				data-backend-messages-dialog={step.kind}
			>
				<DialogHeader>
					<DialogTitle>
						{t("settings.backends.messages.dialog.title", {
							profile: profileId,
						})}
					</DialogTitle>
					<DialogDescription>
						{t("settings.backends.messages.dialog.description", { user, host })}
					</DialogDescription>
				</DialogHeader>
				<div className="flex flex-col gap-3">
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
					{asks === "terminal" && (
						<label className="flex flex-col gap-1.5 text-xs text-muted-foreground">
							{t("settings.backends.messages.terminal.label", { host })}
							<Input
								value={typed}
								onChange={(event) => setTyped(event.target.value)}
								autoComplete="off"
								autoCorrect="off"
								spellCheck={false}
								disabled={busy}
								data-backend-messages-host
							/>
							{/* As the backend's own notes say: an agent that talks to
							    it can send the host too. */}
							<span data-backend-messages-disclosure>
								{t("settings.backends.messages.terminal.disclosure")}
							</span>
						</label>
					)}
					{step.kind === "prompt" && (
						// As `dure profiles messages` does: the code on its own,
						// then what to do with it.
						<div
							className="flex flex-col gap-1.5"
							data-backend-messages-code={step.code}
						>
							<span className="text-xs text-muted-foreground">
								{t("settings.backends.messages.presence.codeLabel")}
							</span>
							<span className="font-mono text-2xl font-semibold tracking-[0.2em] text-foreground tabular-nums">
								{step.code}
							</span>
							<p className="text-sm text-foreground">
								{t("settings.backends.messages.presence.code", {
									code: step.code,
								})}
							</p>
						</div>
					)}
					{step.kind === "opening" && (
						<p className="text-xs text-muted-foreground">
							{t("settings.backends.messages.presence.opening")}
						</p>
					)}
					{error && <ErrorText>{error}</ErrorText>}
				</div>
				<DialogActionFooter
					onCancel={onClose}
					confirmLabel={t(
						asks === "presence"
							? "settings.backends.messages.presence.continue"
							: "settings.backends.messages.terminal.confirm",
					)}
					busyLabel={t(
						asks === "presence"
							? "settings.backends.messages.presence.waiting"
							: "settings.backends.messages.terminal.giving",
					)}
					busy={busy}
					disabled={asks === "terminal" && typed.trim() === ""}
					onConfirm={() =>
						void (asks === "presence" ? askAtThePrompt() : giveWithTheHost())
					}
				/>
			</DialogContent>
		</Dialog>
	);
}
