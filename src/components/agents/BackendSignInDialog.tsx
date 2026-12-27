import { Check, Copy } from "lucide-react";
import { type ReactNode, useEffect, useId, useRef, useState } from "react";
import { FailureLine } from "@/components/common/FailureLine";
import { FormField } from "@/components/common/FormField";
import { KeepWhole } from "@/components/common/KeepWhole";
import { useCopyFeedback } from "@/components/common/useCopyFeedback";
import { Button, ConfirmationButton } from "@/components/ui/button";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogFooter,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { DureLoader } from "@/components/ui/dure-loader";
import { ErrorText } from "@/components/ui/error-text";
import { IconButton } from "@/components/ui/icon-button";
import { Input } from "@/components/ui/input";
import {
	type BackendSignInFailure,
	type BackendSignInRun,
	type BackendSignInState,
	newAccountDirectory,
	runBackendSignIn,
} from "@/lib/agents/backendSignIn";
import { t } from "@/lib/i18n";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import { cn } from "@/lib/utils";
import { PROVIDERS, type Provider } from "@/types";
import { validAnswer } from "../../../cli/lib/contracts/provider-sign-in.mjs";

const LOCAL_FAILURE_COPY: Readonly<Record<BackendSignInFailure, string>> = {
	unreachable: "agents.signIn.local.failed.unreachable",
	outdated: "agents.signIn.local.failed.outdated",
	restarted: "agents.signIn.local.failed.restarted",
	busy: "agents.signIn.local.failed.busy",
	name_taken: "agents.signIn.local.failed.refused",
	expired: "agents.signIn.failed.expired",
	canceled: "agents.signIn.failed.canceled",
	abandoned: "agents.signIn.local.failed.abandoned",
	cli_missing: "agents.signIn.local.failed.cliMissing",
	not_added: "agents.signIn.local.failed.notAdded",
	refused: "agents.signIn.local.failed.refused",
};

const FAILURE_COPY: Readonly<Record<BackendSignInFailure, string>> = {
	unreachable: "agents.signIn.failed.unreachable",
	outdated: "agents.signIn.failed.outdated",
	restarted: "agents.signIn.failed.restarted",
	busy: "agents.signIn.failed.busy",
	name_taken: "agents.signIn.nameTaken",
	expired: "agents.signIn.failed.expired",
	canceled: "agents.signIn.failed.canceled",
	abandoned: "agents.signIn.failed.abandoned",
	cli_missing: "agents.signIn.failed.cliMissing",
	not_added: "agents.signIn.failed.notAdded",
	refused: "agents.signIn.failed.refused",
};

/** A sign-in page as a person checks it: its host and path. The rest of the
 * address is only for the provider. */
function shownPage(url: string): string {
	const { origin, pathname } = new URL(url);
	return url.startsWith(origin + pathname) ? origin + pathname : origin;
}

/** Something the backend showed, with the button that copies all of it. */
function CopyableValue({
	label,
	copyLabel,
	value,
	shown = value,
	className,
}: {
	label: string;
	copyLabel: string;
	value: string;
	/** What of `value` a person reads. */
	shown?: string;
	className: string;
}) {
	const { status, copy } = useCopyFeedback();
	return (
		<div className="grid gap-1.5">
			<span className="text-xs font-medium">{label}</span>
			<div className="flex items-start gap-2 rounded-md bg-surface-sunken py-1.5 pr-1.5 pl-2.5">
				<span
					data-selectable
					className={cn("min-w-0 flex-1 font-mono select-text", className)}
				>
					{shown}
				</span>
				<IconButton title={copyLabel} onClick={() => void copy(value)}>
					{status === "copied" ? <Check /> : <Copy />}
				</IconButton>
			</div>
			{status === "failed" && (
				<ErrorText>{t("common.copyToClipboardFailed")}</ErrorText>
			)}
		</div>
	);
}

/** The code the provider's page shows, sent back to the provider. */
function CodeAnswer({
	run,
	notice,
}: {
	run: BackendSignInRun | undefined;
	notice?: string;
}) {
	const field = useId();
	const [code, setCode] = useState("");
	const [sending, setSending] = useState(false);
	const [problem, setProblem] = useState<string>();
	const send = async () => {
		const answer = code.trim();
		if (!run || sending || !answer) return;
		if (!validAnswer(answer)) {
			setProblem(t("agents.signIn.codeInvalid"));
			return;
		}
		setSending(true);
		setProblem(undefined);
		try {
			await run.answer(answer);
			setCode("");
		} catch {
			setProblem(t("agents.signIn.codeNotSent"));
		} finally {
			setSending(false);
		}
	};
	return (
		<form
			className="grid gap-1.5"
			onSubmit={(event) => {
				event.preventDefault();
				// Not the form this dialog was opened from.
				event.stopPropagation();
				void send();
			}}
		>
			<FormField
				label={t("agents.signIn.pasteCode")}
				htmlFor={field}
				error={problem ?? notice}
			>
				<div className="flex gap-2">
					<Input
						id={field}
						autoComplete="off"
						spellCheck={false}
						value={code}
						onChange={(event) => setCode(event.target.value)}
						className="font-mono"
					/>
					<Button
						type="submit"
						variant="outline"
						disabled={sending || !code.trim()}
					>
						{t("agents.signIn.sendCode")}
					</Button>
				</div>
			</FormField>
		</form>
	);
}

function Progress({ children }: { children: ReactNode }) {
	return (
		<p
			role="status"
			className="flex items-center gap-2 text-xs text-muted-foreground"
		>
			<DureLoader size={14} decorative />
			<span className="min-w-0">{children}</span>
		</p>
	);
}

export interface BackendSignInDialogTarget {
	readonly profileId: string;
	/** The remote backend's display name; omitted when signing in on this computer. */
	readonly server?: string;
	readonly provider: Provider;
	/** The registered account to sign in again; a new one is added without. */
	readonly account?: { readonly name: string; readonly directory: string };
	/** The accounts the server already has, whose names a new one can't take. */
	readonly accounts: readonly { readonly id: string; readonly name: string }[];
}

/** Adds an account on a backend, or signs one in again (#2298): the
 * provider's own sign-in runs on that backend, and this shows its page and
 * codes. Closing the dialog cancels a sign-in that is still going. */
export function BackendSignInDialog({
	target: { profileId, server, provider, account, accounts },
	onSignedIn,
	onClose,
	onCloseAutoFocus,
}: {
	target: BackendSignInDialogTarget;
	onSignedIn?: () => void;
	onClose: () => void;
	onCloseAutoFocus?: (event: Event) => void;
}) {
	const [name, setName] = useState("");
	const [problem, setProblem] = useState<"invalid" | "taken">();
	/** One try, in the folder it names; none while a new account is named. */
	const [attempt, setAttempt] = useState<{ directory?: string } | undefined>(
		account && { directory: account.directory },
	);
	const [state, setState] = useState<BackendSignInState>({ kind: "starting" });
	const [run, setRun] = useState<BackendSignInRun>();
	const form = useId();
	const signedIn = useRef(onSignedIn);
	signedIn.current = onSignedIn;
	const again = account !== undefined;

	useEffect(() => {
		if (!attempt) return;
		const started = runBackendSignIn(
			{ profileId, provider, directory: attempt.directory, again },
			(next) => {
				setState(next);
				if (next.kind === "done") signedIn.current?.();
			},
		);
		setRun(started);
		// A window that closes unmounts nothing.
		window.addEventListener("pagehide", started.cancel);
		return () => {
			window.removeEventListener("pagehide", started.cancel);
			started.cancel();
		};
	}, [attempt, profileId, provider, again]);

	const local = profileId === "local";
	const serverName = server ?? profileId;
	const label = PROVIDERS[provider].label;
	const whole = (key: string, values: Record<string, string> = {}) => (
		<KeepWhole
			text={t(key, { server: serverName, provider: label, ...values })}
			name={serverName}
		/>
	);
	const begin = () => {
		const next = newAccountDirectory(provider, name, accounts);
		setProblem(next.problem);
		if (!next.problem) setAttempt({ directory: next.directory });
	};
	const naming = !attempt;
	const failure = !naming && state.kind === "failed" ? state : undefined;
	const waiting = !naming && state.kind === "waiting" ? state : undefined;
	const done = !naming && state.kind === "done" ? state : undefined;

	return (
		<Dialog open onOpenChange={(open) => !open && onClose()}>
			{/* A click beside it would cancel a sign-in under way. */}
			<DialogContent
				dismiss="escape-only"
				className="sm:max-w-md"
				onOpenAutoFocus={(event) => {
					// A sign-in that starts at once has only Cancel to focus.
					if (!account) return;
					event.preventDefault();
					(event.currentTarget as HTMLElement).focus();
				}}
				onCloseAutoFocus={onCloseAutoFocus}
			>
				<DialogHeader>
					<DialogTitle className="pr-6 leading-snug">
						{account
							? local
								? t("common.loginWithName", {
										provider: label,
										name: account.name,
									})
								: whole("agents.signIn.againTitle", { account: account.name })
							: whole("agents.signIn.addTitle")}
					</DialogTitle>
					<DialogDescription>
						{local
							? t("agents.signIn.local.intro", { provider: label })
							: whole("agents.signIn.intro")}
					</DialogDescription>
				</DialogHeader>

				{naming && (
					<form
						id={form}
						onSubmit={(event) => {
							event.preventDefault();
							event.stopPropagation();
							begin();
						}}
					>
						<FormField
							label={t("agents.signIn.name")}
							description={t("agents.signIn.nameHint")}
							error={
								problem &&
								(problem === "taken"
									? whole("agents.signIn.nameTaken")
									: t("agents.signIn.nameInvalid"))
							}
						>
							<Input
								autoFocus
								autoComplete="off"
								spellCheck={false}
								value={name}
								onChange={(event) => {
									setName(event.target.value);
									setProblem(undefined);
								}}
							/>
						</FormField>
					</form>
				)}

				{!naming && state.kind === "starting" && (
					<Progress>
						{local
							? t("agents.signIn.local.starting")
							: whole("agents.signIn.starting")}
					</Progress>
				)}

				{!naming && state.kind === "finishing" && (
					<Progress>
						{local
							? t("agents.signIn.local.finishing")
							: whole("agents.signIn.finishing")}
					</Progress>
				)}

				{waiting && (
					<>
						<p>
							{waiting.code
								? t("agents.signIn.openAndEnterCode")
								: t("agents.signIn.openAndSignIn")}
						</p>
						<CopyableValue
							label={t("agents.signIn.page")}
							copyLabel={t("common.copyLink")}
							value={waiting.url}
							shown={shownPage(waiting.url)}
							className="text-xs leading-5 break-all"
						/>
						{waiting.code && (
							<CopyableValue
								label={t("agents.signIn.code")}
								copyLabel={t("common.copyCode")}
								value={waiting.code}
								className="text-lg leading-6 tracking-wide"
							/>
						)}
						{waiting.asksForCode && (
							<CodeAnswer run={run} notice={waiting.notice} />
						)}
						<p className="text-xs text-status-warn">
							{t("agents.signIn.caution")}
						</p>
						<Progress>{t("agents.signIn.waiting")}</Progress>
					</>
				)}

				{failure && (
					<div role="alert">
						<FailureLine
							text={
								local
									? t(
											account && failure.reason === "name_taken"
												? LOCAL_FAILURE_COPY.refused
												: LOCAL_FAILURE_COPY[failure.reason],
											{ provider: label },
										)
									: whole(
											// An account signed in again takes no other name.
											account && failure.reason === "name_taken"
												? FAILURE_COPY.refused
												: FAILURE_COPY[failure.reason],
										)
							}
							details={failure.detail}
						/>
					</div>
				)}

				{done && (
					<p role="status">
						{local
							? t("agents.signIn.local.done", {
									account: account?.name ?? done.name,
								})
							: whole("agents.signIn.done", {
									account: account?.name ?? done.name,
								})}
					</p>
				)}

				<DialogFooter>
					{done ? (
						<ConfirmationButton autoFocus onClick={onClose}>
							{t("common.done")}
						</ConfirmationButton>
					) : (
						<>
							{/* Signed in: there is nothing left to cancel. */}
							{(naming || state.kind !== "finishing") && (
								<ConfirmationButton variant="glass" onClick={onClose}>
									{failure ? t("common.close") : t("common.cancel")}
								</ConfirmationButton>
							)}
							{naming && (
								<ConfirmationButton type="submit" form={form}>
									{t("common.login")}
								</ConfirmationButton>
							)}
							{waiting && (
								// Each stage's main button takes the focus, so Enter never
								// falls on Cancel.
								<ConfirmationButton
									autoFocus
									onClick={() => void openExternalUrl(waiting.url)}
								>
									{t("agents.signIn.openPage")}
								</ConfirmationButton>
							)}
							{failure && failure.reason !== "outdated" && (
								<ConfirmationButton
									autoFocus
									onClick={() => {
										setState({ kind: "starting" });
										// A name that is taken is chosen anew.
										setAttempt(
											failure.reason === "name_taken" && !account
												? undefined
												: { directory: failure.directory ?? attempt?.directory },
										);
									}}
								>
									{t("common.retry")}
								</ConfirmationButton>
							)}
						</>
					)}
				</DialogFooter>
			</DialogContent>
		</Dialog>
	);
}
