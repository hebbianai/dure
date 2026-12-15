import { KeyRound, TriangleAlert } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";
import { useHeldAnswers } from "@/components/common/useHeldAnswers";
import { useSshKeyAskerName } from "@/components/ssh/useSshKeyAskState";
import { FLOATING_CARD } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import type { SshKeyAsk, SshKeyAskAnswer } from "@/lib/ipc";
import { errorMessage } from "@/lib/payloadGuards";
import { answerSshHostKeyAsk } from "@/lib/ssh/sshHostTrust";
import {
	dialledAddress,
	filedElsewhere,
	keyAskWarns,
} from "@/lib/ssh/sshKeyAsks";
import { showErrorToast, showToast } from "@/lib/toast";
import type { SshHostConfig } from "@/types";

/** The corner card that asks the person about a registered Host's unknown
 *  key: the address Dure dials and the key, then Accept or Decline. A press
 *  that began in its first moments, or before it moved, answers nothing. A
 *  card that names an earlier key, a fingerprint given that didn't match, or
 *  a key it replaces asks once more before it accepts. Mount it anew, by its
 *  Host and fingerprint, for each key, so a new key starts the hold again. */
export function SshKeyAskCard({
	ask,
	host,
	more,
}: {
	ask: SshKeyAsk;
	host: SshHostConfig;
	/** Further keys waiting after this one. */
	more: number;
}) {
	const [busy, setBusy] = useState(false);
	const [confirming, setConfirming] = useState(false);
	// The confirm puts Accept anyway where Accept stood: it holds again, so
	// a double press never answers both.
	const { answers, pressHandlers } = useHeldAnswers([
		confirming ? "confirm" : "ask",
	]);
	const titleId = useId();
	const effectId = useId();
	const confirmRef = useRef<HTMLButtonElement>(null);
	useEffect(() => {
		if (confirming) confirmRef.current?.focus();
	}, [confirming]);
	const warns = keyAskWarns(ask);
	// The CLI's word for which Agent asked: shown, never checked.
	const asker = useSshKeyAskerName(ask);
	const address = dialledAddress(host);
	// The Host's name, which its caller chose, then its SSH config alias.
	const known = [
		host.name !== address ? host.name : undefined,
		host.sshConfigAlias
			? t("ssh.keyAsk.alias", { alias: host.sshConfigAlias })
			: undefined,
	]
		.filter(Boolean)
		.join(" · ");
	const answer = async (accept: boolean) => {
		setBusy(true);
		try {
			tellOutcome(await answerSshHostKeyAsk(host, ask.fingerprint, accept));
		} catch (error) {
			showErrorToast(t("ssh.keyAsk.failed", { error: errorMessage(error) }));
		} finally {
			setBusy(false);
			setConfirming(false);
		}
	};
	return (
		<section
			aria-labelledby={titleId}
			aria-describedby={effectId}
			data-slot="ssh-key-ask"
			{...pressHandlers}
			className={`pointer-events-auto p-4 text-foreground ${FLOATING_CARD}`}
		>
			<div className="flex items-start gap-2.5">
				<KeyRound
					className="mt-1 size-4 shrink-0 text-muted-foreground"
					aria-hidden
				/>
				<div className="min-w-0 flex-1">
					<h2 id={titleId} className="text-base font-semibold">
						{t("ssh.keyAsk.title")}
					</h2>
					{/* The address Dure dials comes first, alone: the Host's name
					    is whatever its caller chose. */}
					<p className="mt-1 font-mono text-xs break-all select-text">
						{address}
					</p>
					{known && (
						<p className="truncate text-meta text-muted-foreground">
							{known}
						</p>
					)}
				</div>
			</div>
			{warns && (
				// On the card itself, with no frame of its own: each
				// fingerprint on a line of its own, to compare with the key
				// below character by character.
				<div role="note" className="mt-3 flex gap-2 text-meta text-status-warn">
					<TriangleAlert className="mt-0.5 size-3.5 shrink-0" aria-hidden />
					<ul className="flex min-w-0 flex-1 flex-col gap-2">
						{ask.earlier.map((earlier) => (
							<WarnLine
								key={`${earlier.how} ${earlier.fingerprint}`}
								label={t(
									earlier.how === "given"
										? "ssh.keyAsk.earlierGiven"
										: "ssh.keyAsk.earlierShown",
								)}
								fingerprint={earlier.fingerprint}
							/>
						))}
						{ask.replaces.map((fingerprint) => (
							<WarnLine
								key={`replaces ${fingerprint}`}
								label={t("ssh.keyAsk.replaces")}
								fingerprint={fingerprint}
							/>
						))}
						{ask.changedBefore.map((fingerprint) =>
							fingerprint === ask.fingerprint ? (
								<WarnLine key={`changed ${fingerprint}`} label={t("ssh.keyAsk.changedThis")} />
							) : (
								<WarnLine
									key={`changed ${fingerprint}`}
									label={t("ssh.keyAsk.changedOther")}
									fingerprint={fingerprint}
								/>
							),
						)}
					</ul>
				</div>
			)}
			<div className="mt-3 rounded-md bg-muted/50 px-2.5 py-2">
				<p className="font-mono text-xs leading-4 break-all select-text">
					<span className="text-muted-foreground">{ask.keyType}</span>{" "}
					{ask.fingerprint}
				</p>
				{filedElsewhere(ask.name, host) && (
					<p className="mt-1 text-meta text-muted-foreground break-all">
						{t("ssh.keyAsk.filedUnder", { name: ask.name })}
					</p>
				)}
			</div>
			{/* Context only, after the Host and its key: it changes no answer,
			    default or hold. */}
			{asker && (
				<p className="mt-2 truncate text-meta text-muted-foreground">
					{t("ssh.keyAsk.askedBy", { name: asker })}
				</p>
			)}
			<p id={effectId} className="mt-3 text-sm text-muted-foreground">
				{t("ssh.keyAsk.effect")}
			</p>
			{confirming ? (
				<div
					role="alertdialog"
					aria-label={t("ssh.keyAsk.anywayQuestion")}
					className="mt-4 flex justify-end gap-2"
				>
					{/* The card's own button size: the confirm stands where its
					    answers stood. */}
					<Button
						type="button"
						variant="outline"
						size="sm"
						disabled={busy}
						onClick={() => setConfirming(false)}
					>
						{t("common.cancel")}
					</Button>
					<Button
						ref={confirmRef}
						type="button"
						variant="destructive"
						size="sm"
						disabled={busy}
						onClick={(click) => {
							if (answers(click)) void answer(true);
						}}
					>
						{t("ssh.keyAsk.acceptAnyway")}
					</Button>
				</div>
			) : (
				<div className="mt-4 flex items-center justify-end gap-2">
					{more > 0 && (
						<p className="mr-auto text-meta text-muted-foreground">
							{t("ssh.keyAsk.more", { count: more })}
						</p>
					)}
					<Button
						type="button"
						size="sm"
						variant="outline"
						disabled={busy}
						onClick={(click) => {
							if (answers(click)) void answer(false);
						}}
					>
						{t("ssh.keyAsk.decline")}
					</Button>
					<Button
						type="button"
						size="sm"
						// Nothing draws the eye to a key Dure has reasons to doubt.
						variant={warns ? "outline" : "default"}
						disabled={busy}
						onClick={(click) => {
							if (!answers(click)) return;
							if (warns) setConfirming(true);
							else void answer(true);
						}}
					>
						{t("ssh.keyAsk.accept")}
					</Button>
				</div>
			)}
		</section>
	);
}

/** One reason the card warns, and the fingerprint it names on a line of its
 *  own. */
function WarnLine({ label, fingerprint }: { label: string; fingerprint?: string }) {
	return (
		<li>
			{label}
			{fingerprint && (
				<span className="block font-mono break-all select-text">{fingerprint}</span>
			)}
		</li>
	);
}

/** Says what became of an answer that did not do what was asked. The card
 *  goes with its ask either way. */
function tellOutcome(outcome: SshKeyAskAnswer) {
	switch (outcome.outcome) {
		case "accepted":
		case "declined":
			return;
		case "alreadyTrusted":
			showToast(t("ssh.keyAsk.alreadyTrusted"));
			return;
		case "stale":
			showToast(t("ssh.keyAsk.stale"));
			return;
		case "notUnknown":
		case "refused":
			// The app's sentence is English; the person reads their own.
			console.warn("[ssh key ask]", outcome.outcome, outcome.advice);
			showErrorToast(
				t(
					outcome.outcome === "notUnknown"
						? "ssh.keyAsk.notUnknown"
						: "ssh.keyAsk.refused",
				),
			);
			return;
	}
}
