import { type ReactNode, useState } from "react";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { ErrorText } from "@/components/ui/error-text";
import { Input } from "@/components/ui/input";
import { t } from "@/lib/i18n";
import {
	DureBackendRequestError,
	dureBackendRefused,
} from "@/lib/ipc/dureBackend";
import {
	type ClientLinkAsked,
	type ClientLinkConsentsV1,
	waitClientLinkConsent,
} from "@/lib/ipc/dureClientLinkConsents";

/** What each backend refusal says, by its code; anything else is generic. */
const REFUSALS: Readonly<Record<string, string>> = {
	client_link_consent_declined: "declined",
	client_link_consent_busy: "busy",
	client_link_consent_paused: "paused",
	client_link_consent_unavailable: "unavailable",
	client_link_consent_host_mismatch: "hostMismatch",
	// Named where the backend says which, as below; one before #2498 doesn't.
	client_link_consent_same_backend: "sameBackendUnnamed",
	client_link_profile_not_remote: "notRemote",
	client_link_profile_unavailable: "profileUnavailable",
	client_link_key_unavailable: "keyUnavailable",
	client_link_consents_dropped: "consentsDropped",
	client_link_store_failed: "store",
	client_link_removals_unreadable: "removalsUnreadable",
	client_link_removals_unwritable: "removalsUnwritable",
	client_link_relay_needs_consents: "relayNeedsConsents",
	client_link_relay_same_backend: "relaySameBackend",
	client_link_relay_words_too_long: "relayWordsTooLong",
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
	"client_link_removals_unreadable",
]);

function codeOf(error: unknown): string | undefined {
	return error instanceof DureBackendRequestError ? error.code : undefined;
}

/** The name a backend's row shows, by its profile. */
type NameOf = (profileId: string) => string;

/** What a failure says. Only the backend's own refusal says nothing
 * changed; with its answer lost or unreadable, the change may have been
 * made, so the line is read again. */
export function refusalText(error: unknown, nameOf?: NameOf): string {
	if (!(error instanceof DureBackendRequestError)) {
		return t("settings.backends.messages.failed.transport");
	}
	if (error.failure.kind === "contract") {
		return t("settings.backends.messages.failed.invalid");
	}
	if (error.failure.kind !== "operation") {
		return t("settings.backends.messages.failed.transport");
	}
	const through = error.details?.throughProfileId;
	if (
		dureBackendRefused(error, "client_link_consent_same_backend") &&
		typeof through === "string"
	) {
		return t("settings.backends.messages.failed.sameBackend", {
			host: nameOf?.(through) ?? through,
		});
	}
	return t(
		`settings.backends.messages.failed.${REFUSALS[error.code] ?? "other"}`,
	);
}

/** Why this dialog's prompt didn't open. A prompt the person or the system
 * declined at once did show, briefly, and one that is busy shows for another
 * request. Only the backend's own refusal says that none opened. */
function beforeAnyPromptText(error: unknown, nameOf?: NameOf): string {
	const code = codeOf(error);
	if (code === "client_link_consent_declined") {
		return t("settings.backends.messages.failed.closedAtOnce");
	}
	const why = refusalText(error, nameOf);
	if (code === "client_link_consent_busy") return why;
	const refused =
		error instanceof DureBackendRequestError &&
		error.failure.kind === "operation";
	return `${why} ${t(`settings.backends.messages.failed.${refused ? "noPrompt" : "cancelPrompt"}`)}`;
}

type Step =
	| { readonly kind: "choose" }
	| { readonly kind: "opening" }
	| { readonly kind: "prompt"; readonly code: string }
	| { readonly kind: "giving" };

/** Asks the person for a consent, a profile's or a relay's, the way this
 * computer's backend asks: at this Mac's prompt, showing the code the
 * backend chose for it, or with the host they type, which the backend
 * checks. What is being consented to is the caller's `choice`. */
export function BackendConsentDialog({
	title,
	description,
	choice,
	host,
	hostMismatch = t("settings.backends.messages.failed.hostMismatch"),
	asks,
	nameOf,
	ask,
	put,
	onClose,
	onRefresh,
	onGiven,
}: {
	title: string;
	description: string;
	/** What the person chooses before asking; fixed while it asks. */
	choice: (busy: boolean) => ReactNode;
	/** The host the person types where the backend asks at a terminal: of
	 * the backend the consent opens up. */
	host: string;
	/** What a typed host other than `host` is told, when the profile's own
	 * wording would name the wrong one. */
	hostMismatch?: string;
	asks: ClientLinkConsentsV1["asks"];
	/** Names another backend that a refusal names. */
	nameOf?: NameOf;
	/** macOS: has the backend show its prompt. */
	ask: () => Promise<ClientLinkAsked>;
	/** Elsewhere: gives the consent with the host as typed. */
	put: (typedHost: string) => Promise<{ readonly othersDropped: boolean }>;
	onClose: () => void;
	/** Reads the consents again, the dialog staying open. */
	onRefresh: () => Promise<void>;
	/** The consent was given: the dialog closes. */
	onGiven: (recorded: { readonly othersDropped: boolean }) => Promise<void>;
}) {
	const [typed, setTyped] = useState("");
	const [step, setStep] = useState<Step>({ kind: "choose" });
	const [error, setError] = useState<string>();
	const busy = step.kind !== "choose";
	const askAtThePrompt = async () => {
		setError(undefined);
		setStep({ kind: "opening" });
		let asked: ClientLinkAsked;
		try {
			asked = await ask();
		} catch (failure) {
			setError(beforeAnyPromptText(failure, nameOf));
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
			setError(hostMismatch);
			return;
		}
		setStep({ kind: "giving" });
		let given: { readonly othersDropped: boolean };
		try {
			given = await put(typed.trim());
		} catch (failure) {
			setError(refusalText(failure, nameOf));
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
					<DialogTitle>{title}</DialogTitle>
					<DialogDescription>{description}</DialogDescription>
				</DialogHeader>
				<div className="flex flex-col gap-3">
					{choice(busy)}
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
