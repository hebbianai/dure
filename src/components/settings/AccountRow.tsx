import { type ReactNode, useEffect, useId } from "react";
import { type AccountMenuItems, useAccountActions } from "@/components/settings/AccountActions";
import { Button } from "@/components/ui/button";
import { Titled } from "@/components/ui/tooltip";
import { signInTitle } from "@/lib/agents/chat/chatSignIn";
import { useLoginIdentity } from "@/lib/agents/loginIdentity";
import { codexSignInHome, signInKeepsWorkingLogin } from "@/lib/agents/providers";
import { t } from "@/lib/i18n";
import { hasSignedOutContext, type SignedOutDetail } from "@/lib/usage/signedOutDetail";
import { accountSignInExpiryText, accountSignedOutText } from "@/lib/usage/usageLabels";
import { cn } from "@/lib/utils";
import type { AccountProfile, Provider } from "@/types";

/** The login a row stands for: an account profile, or the provider's default
 *  login without `account`. */
export interface AccountLogin {
	provider: Provider;
	account?: AccountProfile;
	/** The row's name, which titles its sign-in pane. */
	name: string;
	issue?: ReactNode;
	onIdentity?: (id: string, out: boolean) => void;
	usage: ReactNode;
	/** Why the usage shown is not current, and what renews it. */
	usageNote?: { label: string; hint: string };
	/** Whether a launch on this computer finds the login signed in, as its
	 * backend observed it; null or absent when that is not known. */
	signedIn?: boolean | null;
	/** When and how Dure last saw this login signed out, if known. */
	signedOutDetail?: SignedOutDetail | null;
	/** Epoch milliseconds when the provider says this sign-in ends, if known. */
	loginExpiresAtMs?: number | null;
	setup?: ((label: string) => void) | "cli";
	onSignIn: () => void;
	first?: boolean;
}

/** A row's identity line and trailing slot: who its login is signed in as
 *  and the login's usage, or, once the provider holds no login there or the
 *  backend found the one it holds refused, "Signed out" and a sign-in in
 *  place of the stale usage and its note. The active login says what that
 *  costs, since new agents start on it. */
function useAccountLoginParts(
	{
		provider,
		account,
		name,
		issue,
		onIdentity,
		usage,
		usageNote,
		signedIn,
		signedOutDetail,
		loginExpiresAtMs,
		setup,
		onSignIn,
		first,
	}: AccountLogin,
	active: boolean,
	items?: AccountMenuItems,
): {
	desc: ReactNode;
	trailing: ReactNode;
	usageNote?: AccountLogin["usageNote"];
	expiryNote?: string;
	signInNote?: ReactNode;
	setupId?: string;
	menu?: ReactNode;
} {
	const descriptionId = useId();
	const identity = useLoginIdentity(provider, account?.dir);
	const home = first ? undefined : codexSignInHome(provider, account?.dir);
	const refused = identity?.status === "unauthenticated";
	useEffect(() => {
		onIdentity?.(account?.id ?? `system:${provider}`, refused);
	}, [account?.id, provider, refused, onIdentity]);
	const signedOut = !issue && (refused || signedIn === false);
	const canSignInWorking = !first && signInKeepsWorkingLogin(provider);
	const expiryNote = !issue && !signedOut ? (accountSignInExpiryText(loginExpiresAtMs) ?? undefined) : undefined;
	const inlineSignInAgain = Boolean(expiryNote) && canSignInWorking;
	const actions = useAccountActions(
		home,
		name,
		signedOut ? undefined : onSignIn,
		identity,
		items,
		canSignInWorking && !inlineSignInAgain,
	);
	const detail = [identity?.email, identity?.plan].filter(Boolean).join(" · ");
	if (issue) return { ...actions, desc: detail, trailing: <span className="text-xs text-status-warn">{issue}</span> };
	const reserve = !detail && actions.pending && !actions.signInNote;
	const next = !signedOut && setup && !first && identity !== undefined ? setup : undefined;
	const finish = next && next !== "cli" ? next : undefined;
	const setupId = next ? descriptionId : undefined;
	const description = next && (
		<span id={setupId}>
			{t(next === "cli" ? "settings.accounts.antigravitySetupCli" : "settings.accounts.antigravitySetup")}
		</span>
	);
	if (!signedOut && !finish) {
		// On first open, hold the address slot until both reads finish.
		// A returning warning already reserves its own space.
		return {
			desc: description || (reserve ? "\u00a0" : detail),
			setupId,
			trailing: inlineSignInAgain ? (
				<div className="flex items-center gap-2">
					{usage}
					<Button
						type="button"
						size="xs"
						variant="outline"
						className="shrink-0"
						aria-label={signInTitle(provider, name)}
						onClick={(event) => {
							// The row itself selects the account.
							event.stopPropagation();
							onSignIn();
						}}
					>
						{t("agents.signIn.again")}
					</Button>
				</div>
			) : (
				usage
			),
			usageNote,
			expiryNote,
			...actions,
		};
	}
	const button = finish
		? !account && identity?.status !== "authenticated" && signedIn !== true
			? t("settings.accounts.signInAndFinishSetup")
			: t("settings.accounts.finishSetup")
		: t("common.login");
	const label = finish ? `${button} · ${name}` : signInTitle(provider, name);
	const signedOutStatus = accountSignedOutText(signedOutDetail, provider);
	return {
		...actions,
		setupId,
		usageNote: finish && usageNote,
		desc: finish ? (
			<div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
				{description}
				{usage}
			</div>
		) : active ? (
			<span className="whitespace-normal font-medium text-status-warn">
				{hasSignedOutContext(signedOutDetail)
					? t("settings.accounts.activeSignedOutDetail", { status: signedOutStatus })
					: t("settings.accounts.activeSignedOut")}
			</span>
		) : (
			<>
				<span className="text-status-warn">{signedOutStatus}</span>
				{detail && ` · ${detail}`}
			</>
		),
		trailing: (
			<Button
				type="button"
				size="xs"
				variant={active && !finish ? "default" : "outline"}
				wrap={!!finish}
				className={finish ? "text-center @md:max-w-[48cqw]" : "shrink-0"}
				aria-label={label}
				aria-describedby={setupId}
				onClick={(event) => {
					// The row itself selects the account.
					event.stopPropagation();
					if (finish) finish(label);
					else onSignIn();
				}}
			>
				{button}
			</Button>
		),
	};
}

/** A fact about the account under its description, with what it means as
 *  its tooltip when it needs one. */
function AccountNote({ slot, text, hint }: { slot: string; text: string; hint?: string }) {
	return (
		<Titled title={hint}>
			<p data-slot={slot} className="w-full text-meta text-muted-foreground">
				{text}
			</p>
		</Titled>
	);
}

export function AccountRow({
	active,
	login,
	onSelect,
	items,
	editor,
	note,
}: {
	active: boolean;
	login: AccountLogin;
	onSelect: () => void;
	items?: AccountMenuItems;
	/** A fact about the account under its description. */
	note?: string;
	editor?: ReactNode;
}) {
	const { desc, trailing, usageNote, expiryNote, signInNote, menu, setupId } = useAccountLoginParts(login, active, items);
	return (
		<div
			onClick={onSelect}
			className="grid w-full cursor-pointer grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-x-2 gap-y-1 py-1.5 outline-offset-2 @md:grid-cols-[auto_minmax(0,1fr)_minmax(0,auto)_auto]"
			role="radio"
			aria-checked={active}
			aria-label={login.name}
			aria-describedby={setupId}
			tabIndex={0}
			onKeyDown={(event) => {
				if (event.target !== event.currentTarget) return;
				if (event.key.startsWith("Arrow")) {
					event.preventDefault();
					const options = Array.from(event.currentTarget.parentElement!.querySelectorAll<HTMLElement>('[role="radio"]'));
					const delta = event.key === "ArrowLeft" || event.key === "ArrowUp" ? -1 : 1;
					const next = options[(options.indexOf(event.currentTarget) + options.length + delta) % options.length];
					next.focus();
					next.click();
				} else if (event.key === " " || event.key === "Enter") {
					event.preventDefault();
					onSelect();
				}
			}}
		>
			<span
				className={cn(
					"flex size-3.5 items-center justify-center rounded-full border",
					active ? "border-primary" : "border-border",
				)}
			>
				{active && <span className="size-2 rounded-full bg-primary" />}
			</span>
			<div className="min-w-0 text-sm font-medium [overflow-wrap:anywhere]">{editor ?? login.name}</div>
			{desc && <div className="col-start-2 col-end-[-1] text-xs text-muted-foreground [overflow-wrap:anywhere]">{desc}</div>}
			<div className="col-start-2 flex min-w-0 justify-start @md:col-start-3 @md:row-start-1 @md:justify-end">{trailing}</div>
			{/* Every row keeps the menu's column, so the usage column lines up. */}
			<span
				aria-hidden={menu ? undefined : true}
				className="col-start-3 row-start-1 flex h-5 @md:col-start-4 w-6 items-center justify-center"
				onClick={menu ? (e) => e.stopPropagation() : undefined}
			>
				{menu}
			</span>
			{(signInNote || expiryNote || usageNote || note) && (
				<div className="col-start-2 col-end-[-1] flex min-w-0 flex-col gap-1.5">
					{signInNote}
					{expiryNote && (
						<p data-slot="account-expiry-note" className="w-full text-meta text-status-warn">
							{expiryNote}
						</p>
					)}
					{usageNote && <AccountNote slot="account-usage-note" text={usageNote.label} hint={usageNote.hint} />}
					{note && <AccountNote slot="account-note" text={note} />}
				</div>
			)}
		</div>
	);
}
