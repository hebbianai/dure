import { openUrl, revealItemInDir } from "@tauri-apps/plugin-opener";
import { ExternalLink, Folder, PenLine, Plus, Trash2, TriangleAlert } from "lucide-react";
import { Fragment, type ReactNode, useEffect, useId, useMemo, useState } from "react";
import { ProviderGlyph } from "@/components/agents/ProviderLogo";
import { type AccountMenuItems, useAccountActions } from "@/components/settings/AccountActions";
import { AccountNameEditor } from "@/components/settings/AccountNameEditor";
import { PageTitle } from "@/components/settings/PageTitle";
import { BackendServerSelect } from "@/components/common/BackendServerSelect";
import { Disclosure } from "@/components/ui/disclosure";
import { useProviderDetails } from "./ProvidersPage";
import { LaunchPermissions } from "./AgentLaunchPreferences";
import { ProviderLaunchFeatures } from "./ProviderLaunchFeatures";
import { RecoveryRule } from "./AccountRecoverySettings";
import { useAccountRecoverySettings } from "./useAccountRecoverySettings";
import { AccountUsageSummary } from "./AccountUse";
import { accountAttention, agentAccountUsage, accountUsageSummary } from "@/lib/settings/agentAccountUsage";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { AccountServersRow } from "@/components/settings/AccountServersRow";
import { useAccountsPageState, useAccountFolders } from "@/components/settings/useAccountsPageState";
import { useSignInDialog } from "@/components/agents/useSignInDialog";
import { Alert } from "@/components/ui/alert";
import { SectionTitle } from "./SettingsSection";
import { Button } from "@/components/ui/button";
import { DropdownMenuItem, DropdownMenuLabel, DropdownMenuSeparator } from "@/components/ui/dropdown-menu";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import { Input } from "@/components/ui/input";
import { Titled } from "@/components/ui/tooltip";
import { useRecentUsage } from "@/components/usage/useRecentUsage";
import { accountsWithoutAgentRuns } from "@/lib/agents/accountAgentRuns";
import { appAccountReadings, registryLoginChoices } from "@/lib/agents/agentAccountChoices";
import { preflightAccountProfileCreation } from "@/lib/agents/accountProfilePreflight";
import { accountInRecovery, removeAccountFromApp } from "@/lib/agents/accountRemoval";
import { accountNameRefusal, accountNameTaken } from "@/lib/agents/accountRename";
import { useAvailableProviders } from "@/lib/agents/agentInstalls";
import { useRegisteredAccountSync } from "@/lib/agents/registeredAccountSync";
import { CHECKED_PROVIDERS, isCheckedProvider } from "@/lib/usage/accountUsageProfiles";
import { accountLoginUsage, SERVED_LOGINS } from "@/lib/usage/accountUsageSnapshots";
import {
	type SignedOutDetail,
	hasSignedOutContext,
} from "@/lib/usage/signedOutDetail";
import { accountSignInExpiryText, accountSignedOutText } from "@/lib/usage/usageLabels";
import { useOnShown } from "@/components/usage/useOnShown";
import type { AgentPart } from "@/lib/settings/settingsNavigation";
import { refreshBackendLogins } from "@/lib/agents/backendLoginRegistry";
import { signInTitle } from "@/lib/agents/chat/chatSignIn";
import type { CredentialProfileRecovery } from "@/lib/agents/credentialSwitchRecovery";
import { useLoginIdentity } from "@/lib/agents/loginIdentity";
import { antigravitySetup, providerSignIn } from "@/lib/agents/providerSignIn";
import {
	accountProviders,
	accountThroughDureFolderName,
	providerAccountDirectoryName,
	signInKeepsWorkingLogin,
	supportsAccounts,
	supportsLimitResetContinuation,
	supportsStructuredChat,
	codexSignInHome,
} from "@/lib/agents/providers";
import { registryKeeps, directoryName, loginReferenceIds } from "@/lib/agents/registeredLoginAccounts";
import { t } from "@/lib/i18n";
import { createAccountDir } from "@/lib/ipc";
import { showToast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { type AccountProfile, PROVIDERS, type Provider } from "@/types";

/** The login a row stands for: an account profile, or the provider's default
 *  login without `account`. */
interface AccountLogin {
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
	{ provider, account, name, issue, onIdentity, usage, usageNote, signedIn, signedOutDetail, loginExpiresAtMs, setup, onSignIn, first }: AccountLogin,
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

function AccountRow({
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

function AccountRecoveryNotice({ recovery }: { recovery: CredentialProfileRecovery }) {
	return (
		<Alert icon={false} tone="warn" role="alert" className="grid gap-1">
			<div className="flex items-center gap-2 font-medium text-status-warn">
				<TriangleAlert className="size-4 shrink-0" />
				{t("settings.accounts.recovery.profileUntouched")}
			</div>
			<p>
				{t("settings.accounts.recovery.profileIncompatible", {
					name: recovery.accountName,
					path: recovery.profileDirectory,
					provider: PROVIDERS[recovery.provider].label,
				})}
			</p>
			<p className="text-muted-foreground">
				{t("settings.accounts.recovery.removeKeepsFiles")}{" "}
				<code>{t("settings.accounts.recovery.errorCode", { code: recovery.errorCode })}</code>
			</p>
		</Alert>
	);
}

export function AccountsPage({
	embedded,
	target,
	recovery,
	initialAddingProvider,
}: {
	embedded?: boolean;
	target?: { route: string; part?: AgentPart; provider?: Provider; server?: string };
	recovery?: CredentialProfileRecovery;
	initialAddingProvider?: Provider;
}) {
	const { accounts, skip, activeAccounts, addAccount, setActiveAccount, presentations, agents } = useAccountsPageState();
	const available = useAvailableProviders();
	const loginProviders = useMemo(accountProviders, []);
	const [opened, setOpened] = useState<Provider | undefined>(target?.provider ?? recovery?.provider ?? initialAddingProvider);
	const rule = useAccountRecoverySettings({
		backendId: target?.server ?? "local",
		provider: opened,
		providers: loginProviders,
	});
	const local = rule.backendId === "local";
	const { u5, checkWhenBehind } = useRecentUsage(accounts, true);
	useOnShown(local ? () => void checkWhenBehind(CHECKED_PROVIDERS) : undefined, rule.backendId ?? "local");
	const { root, folders } = useAccountFolders(accounts, local);
	const synced = useRegisteredAccountSync(local && !!root, root);
	const observed = rule.registries;
	const registry = local
		? loginProviders.flatMap((providerId) => {
				const entry = observed.get(providerId) ?? synced?.find((item) => item.providerId === providerId);
				return entry ? [{ ...entry, providerId, agentRan: entry.agentRan ?? null }] : [];
			})
		: [];
	const [tools, setTools] = useState<Provider>();
	const withoutAgentRuns = accountsWithoutAgentRuns(registry, accounts);
	const providers = [...new Set([...available, ...accounts.map((a) => a.provider)])];
	const cli = useProviderDetails(providers, !!embedded && local);
	const [signedOut, setSignedOut] = useState<ReadonlySet<string>>(new Set());
	const onIdentity = useMemo(
		() => (id: string, out: boolean) =>
			setSignedOut((prev) => {
				if (prev.has(id) === out) return prev;
				const next = new Set(prev);
				if (out) next.add(id);
				else next.delete(id);
				return next;
			}),
		[],
	);
	const [adding, setAdding] = useState<Provider | null>(
		recovery?.provider ?? (initialAddingProvider && supportsAccounts(initialAddingProvider) ? initialAddingProvider : null),
	);
	const [draft, setDraft] = useState(recovery?.suggestedName ?? "");
	const [error, setError] = useState<{
		provider: Provider;
		message: string;
	} | null>(null);
	const [submitting, setSubmitting] = useState(false);
	const [renaming, setRenaming] = useState<string | null>(null);
	/** Account id awaiting in-place removal confirmation (SOUL §6). */
	const [confirmingRemoveId, setConfirmingRemoveId] = useState<string | null>(null);
	/** Accounts whose confirmed removal is under way: their rows wait. */
	const [removing, setRemoving] = useState<ReadonlySet<string>>(new Set());
	const nowSec = Date.now() / 1000;

	const terminal = useSignInDialog();
	const [newAccountId, setNewAccountId] = useState<string>();
	const signIn = (provider: Provider, name: string, account?: AccountProfile, first = false) => {
		setNewAccountId(first ? account?.id : undefined);
		const target = providerSignIn(provider, name, account, first);
		void terminal.open({
			...target,
			onSignedIn: () => {
				target.onSignedIn();
				void refreshBackendLogins("local", provider);
			},
		});
	};

	const add = async (provider: Provider) => {
		const name = draft.trim();
		if (!name || submitting) return;
		// Two accounts of one provider never share a name (#2659).
		if (accountNameTaken(provider, name)) {
			setError({ provider, message: accountNameRefusal(provider, name, "taken") });
			return;
		}
		setSubmitting(true);
		setError(null);
		try {
			await preflightAccountProfileCreation(provider);
			// Such a provider's account signs in through the backend, which
			// names its folder with lowercase letters, digits, - and _ only.
			const folder = PROVIDERS[provider].accountsThroughDure
				? accountThroughDureFolderName(
						name,
						accounts
							.filter((a) => a.provider === provider)
							.map((a) => providerAccountDirectoryName(a).slice(provider.length + 1)),
					)
				: name;
			const result = await createAccountDir(provider, folder);
			// A path alone from an older desktop does not prove the folder is new.
			const { dir, created } = typeof result === "string" ? { dir: result, created: false } : result;
			const acc = addAccount({ provider, name, dir });
			setDraft("");
			setAdding(null);
			signIn(provider, acc.name, acc, created);
		} catch (e) {
			setError({ provider, message: String(e) });
		} finally {
			setSubmitting(false);
		}
	};

	const listed = (p: Provider) =>
		cli.installed.includes(p) ||
		cli.status(p).key === "installed" ||
		cli.status(p).key === "unusable" ||
		accounts.some((a) => a.provider === p);
	const installed = embedded ? providers.filter(listed) : providers;
	const visible = local ? installed : rule.supportedProviders;
	const accountsTarget = target?.route === "accounts" || target?.route === "providers";
	const destinations = target?.server && target.server !== "local" ? rule.supportedProviders : installed;
	const remaining = providers.filter((p) => !listed(p));
	const mixed = available.some((p) => skip[p]) && available.some((p) => PROVIDERS[p].skipPermFlag && !skip[p]);
	const initial =
		target?.provider ??
		(target?.part === "actions" ? accounts[0]?.provider : undefined) ??
		(target?.part === "reset" ? providers.find(supportsLimitResetContinuation) : undefined) ??
		(accountsTarget && target.part !== "install" && target.part !== "installed"
			? (destinations.find(supportsAccounts) ?? destinations[0] ?? remaining[0])
			: undefined);
	// Apply a new link before the dialog scrolls and focuses its target.
	// A sibling fold changing route leaves the current provider alone.
	const [previous, setPrevious] = useState<typeof target>();
	if (previous !== target) {
		setPrevious(target);
		if (accountsTarget || target?.part || target?.provider) rule.setBackendId(target.server ?? "local");
		if (initial) setOpened(initial);
	}
	const offline = !local && visible.length > 0 && visible.every((provider) => rule.failed.has(provider));
	function renderProvider(provider: Provider) {
		const manageable = supportsAccounts(provider);
		const setupFor = (open: boolean | undefined, account?: AccountProfile): AccountLogin["setup"] => {
			if (!open || !PROVIDERS[provider].accountsThroughDure) return;
			const status = cli.status(provider).key;
			if (status === "missing" || status === "unusable" || (status !== "installed" && !cli.installed.includes(provider)))
				return "cli";
			return (label) => {
				setNewAccountId(undefined);
				void terminal.open(antigravitySetup(label, account));
			};
		};
		const activeId = activeAccounts[provider];
		const pool = local && manageable ? accounts.filter((a) => a.provider === provider) : [];
		const entry = observed.get(provider);
		const readings = local && entry ? appAccountReadings(provider, entry, pool) : undefined;
		const rows = pool
			.map((a) => {
				const reading = readings?.get(a.id);
				const folder = directoryName(a);
				const ids = loginReferenceIds(a, registry);
				if (folder && !ids.includes(folder)) ids.push(...loginReferenceIds({ provider, id: folder }, registry));
				const generation = entry?.profiles.find((p) => ids.includes(p.referenceId))?.credentialGeneration;
				const missing =
					folders && root && a.dir.replace(/\\/g, "/").startsWith(`${root.replace(/\\/g, "/")}/`) && !folders.has(folder ?? "");
				const old: string[] = [];
				let model: string | undefined;
				for (const agent of agents) {
					const profile = agent.executionProfile;
					if (
						agent.provider !== provider ||
						agentBackendProfileId(agent) !== "local" ||
						profile?.kind !== "credential_reference" ||
						!ids.includes(profile.reference_id)
					)
						continue;
					if (generation && profile.credential_generation && profile.credential_generation !== generation) old.push(agent.name);
					else {
						const shown = presentations[agent.id];
						if (shown?.routeAuthority.profileId === "local") model ??= shown.launchSelection.model ?? undefined;
					}
				}
				const use = agentAccountUsage(provider, a.id, nowSec, u5 ?? undefined, reading, model);
				const remove = PROVIDERS[provider].accountsThroughDure || !registryKeeps(a, registry);
				const issue = missing && (
					<>
						{t("settings.agents.missing")}{" "}
						<Button
							size="xs"
							variant="outline"
							onClick={(e) => {
								e.stopPropagation();
								if (remove) setConfirmingRemoveId(a.id);
								else signIn(provider, a.name, a);
							}}
						>
							{!remove
								? t("common.login")
								: t(
										PROVIDERS[provider].accountsThroughDure
											? "settings.accounts.removeAccount"
											: "settings.accounts.removeFromApp",
									)}
						</Button>
					</>
				);
				const blocked = !!missing || signedOut.has(a.id) || reading?.signedIn === false;
				return { a, reading, use, issue, remove, old, blocked, missing, group: blocked ? 1 : use?.full ? 2 : 0 };
			})
			.sort((a, b) => a.group - b.group || (a.use?.used ?? -1) - (b.use?.used ?? -1));
		const system = t("agents.account.defaultCli");
		const localSignedOut = (id?: string) =>
			u5 && isCheckedProvider(provider)
				? (accountLoginUsage(SERVED_LOGINS[provider](u5), id)?.signedOut ?? null)
				: null;
		const own = local && manageable ? agentAccountUsage(provider, undefined, nowSec, u5 ?? undefined) : undefined;
		const active = pool.find((a) => a.id === activeId);
		const next = active?.name ?? system;
		const logins =
			!local && entry
				? registryLoginChoices(provider, entry).choices.map((choice) => ({
						blocked: choice.reading?.signedIn === false,
						use: agentAccountUsage(provider, choice.id, nowSec, null, choice.reading),
					}))
				: rows;
		const systemOut = local && !active && signedOut.has(`system:${provider}`);
		const attention = accountAttention(logins, systemOut);
		const shown = !embedded || opened === provider;
		const selected = rule.supportedProviders.includes(provider) && opened === provider;
		const notices = local ? cli.attention(provider) : [];
		const crowded = attention.length + notices.length > 1;
		const summary = accountUsageSummary(logins, systemOut ? undefined : own, local && !active);
		return (
			<section
				key={provider}
				data-provider={provider}
				data-destination={provider === initial ? "" : undefined}
				className="@container min-w-0 border-b border-border [&_details:not([open])>summary>svg]:rotate-0"
			>
				<Disclosure
					open={shown}
					onOpenChange={(open) => {
						if (!embedded) return;
						if (open) setOpened(provider);
						else if (!open) setOpened((current) => (current === provider ? undefined : current));
					}}
					summaryClassName="items-start py-3 [&>svg]:mt-1 [&>span]:flex-1 [&>span]:whitespace-normal [&>span]:overflow-visible"
					bodyClassName="mt-0 flex flex-col gap-3 pb-4"
					label={
						<span className="flex flex-wrap items-center gap-x-2 gap-y-1 @lg:gap-x-4">
							<span className="flex items-center gap-2 text-sm">
								<ProviderGlyph provider={provider} className="size-5 shrink-0" />
								<span>{PROVIDERS[provider].label}</span>
							</span>
							{embedded && (
								<>
									{local && manageable && (
										<span className="@container/next min-w-12 flex-1 text-muted-foreground">
											<Titled title={next}>
												<span className="flex gap-1">
													<span className="sr-only shrink-0 @min-[8rem]/next:not-sr-only">{t("settings.agents.next")} ·</span>
													<span className="truncate">{next}</span>
												</span>
											</Titled>
										</span>
									)}
									{attention.length > 0 && <span className="text-status-warn">{attention.join(" · ")}</span>}
									{local && mixed && skip[provider] && <span>{t("agents.chat.permissionSkip")}</span>}
									{notices.map((text) => (
										<span key={text} className="text-status-warn">
											{text}
										</span>
									))}
									{rule.failed.has(provider) && (
										<span className="text-status-warn">{t("settings.backends.status.unreachable")}</span>
									)}
									{summary && (
										<span className={cn("ml-auto text-muted-foreground", crowded && logins.length > 1 && "hidden @lg:inline")}>
											{summary}
										</span>
									)}
								</>
							)}
						</span>
					}
				>
					{local && manageable && (
						<div data-part="next" role="radiogroup" aria-label={t("settings.agents.next")} className="flex flex-col">
							<span className="text-xs text-muted-foreground">{t("settings.agents.next")}</span>
							<AccountRow
								active={!active}
								login={{
									provider,
									name: system,
									onIdentity,
									signedOutDetail: localSignedOut(undefined),
									usage: <AccountUsageSummary use={own} />,
									usageNote: own?.note,
									setup: setupFor(entry?.defaultFirstSetupOpen),
									onSignIn: () => signIn(provider, system),
								}}
								onSelect={() => setActiveAccount(provider, undefined)}
							/>
							{rows.map(({ a, reading, use, issue, remove, old }) => (
								<Fragment key={a.id}>
									{confirmingRemoveId === a.id || removing.has(a.id) ? (
										<InlineConfirmRow
											question={[
												t(
													PROVIDERS[provider].accountsThroughDure
														? "settings.accounts.removeSignedInConfirm"
														: "settings.accounts.removeConfirm",
													{ name: a.name },
												),
												accountInRecovery(a, registry) && t("settings.accounts.removeLeavesRecovery"),
											]
												.filter(Boolean)
												.join(" ")}
											wholeQuestion={accountInRecovery(a, registry)}
											confirmLabel={t(removing.has(a.id) ? "common.removing" : "settings.accounts.removeConfirmLabel")}
											busy={removing.has(a.id)}
											onConfirm={() => {
												setError(null);
												setRemoving((ids) => new Set(ids).add(a.id));
												void removeAccountFromApp(a, registry, terminal.open).then((outcome) => {
													setRemoving((ids) => new Set([...ids].filter((id) => id !== a.id)));
													setConfirmingRemoveId((id) => (id === a.id ? null : id));
													if (outcome === "removed") void refreshBackendLogins("local", provider);
													if (outcome === "recovery_failed")
														setError({
															provider,
															message: t("settings.accounts.removeKeptInRecovery", {
																name: a.name,
															}),
														});
												});
											}}
											onCancel={() => !removing.has(a.id) && setConfirmingRemoveId(null)}
										/>
									) : (
										<AccountRow
											active={activeId === a.id}
											login={{
												provider,
												account: a,
												name: a.name,
												issue,
												onIdentity,
												first: a.id === newAccountId && !!terminal.dialog,
												signedIn: reading?.signedIn,
												signedOutDetail: reading ? reading.signedOut : localSignedOut(a.id),
												loginExpiresAtMs: reading?.loginExpiresAtMs,
												setup: setupFor(reading?.firstSetupOpen, a),
												usage: <AccountUsageSummary use={use} />,
												usageNote: use?.note,
												onSignIn: () => signIn(provider, a.name, a),
											}}
											onSelect={() => setActiveAccount(provider, a.id)}
											note={
												old.length
													? t("settings.agents.readded", { names: old.join(", ") })
													: !reading?.firstSetupOpen && withoutAgentRuns.has(a.id)
														? t("settings.accounts.noAgentRanYet")
														: undefined
											}
											editor={
												renaming === a.id ? (
													<AccountNameEditor account={a} onClose={() => setRenaming(null)} setError={setError} />
												) : undefined
											}
											items={(signIn) => (
												<>
													<DropdownMenuLabel
														data-selectable
														title={a.dir}
														className="whitespace-normal break-all text-meta font-normal text-muted-foreground"
													>
														{a.dir}
													</DropdownMenuLabel>
													<DropdownMenuItem
														onSelect={() => {
															void revealItemInDir(a.dir).catch(() => showToast(t("common.openFailedPathMissing")));
														}}
													>
														<Folder />
														{t("settings.storage.revealInFolder")}
													</DropdownMenuItem>
													<DropdownMenuSeparator />
													<DropdownMenuItem onSelect={() => setRenaming(a.id)}>
														<PenLine />
														{t("settings.accounts.rename")}
													</DropdownMenuItem>
													{PROVIDERS[provider].accountUrl && (
														<DropdownMenuItem
															onSelect={() => {
																const url = PROVIDERS[provider].accountUrl;
																if (url) openUrl(url).catch(() => {});
															}}
														>
															<ExternalLink />
															{t("settings.accounts.openAccountPage")}
														</DropdownMenuItem>
													)}
													{signIn}
													{/* A CLI registration would return on the next sync. */}
													{remove && (
														<>
															<DropdownMenuSeparator />
															<DropdownMenuItem variant="destructive" onSelect={() => setConfirmingRemoveId(a.id)}>
																<Trash2 />
																{t(
																	PROVIDERS[provider].accountsThroughDure
																		? "settings.accounts.removeAccount"
																		: "settings.accounts.removeFromApp",
																)}
															</DropdownMenuItem>
														</>
													)}
												</>
											)}
										/>
									)}
								</Fragment>
							))}
						</div>
					)}
					{local && !manageable && (
						<span>
							<span>{system}</span> ·{" "}
							{PROVIDERS[provider].accountsThroughDure
								? t("settings.accounts.separationNeedsPosix", { label: PROVIDERS[provider].label })
								: t("settings.accounts.separationUnsupported")}
						</span>
					)}
					{embedded && selected && (
						<RecoveryRule state={rule} expanded={!local || !!target?.server || target?.part === "reset"} />
					)}
					{local && manageable && (
						<>
							<Button
								data-part="add"
								variant="outline"
								size="sm"
								className="self-start"
								onClick={() => {
									setDraft("");
									setError(null);
									setAdding((p) => (p === provider ? null : provider));
								}}
							>
								<Plus />
								{t("settings.accounts.add")}
							</Button>
							{adding === provider && (
								<div className="flex gap-2">
									<Input
										name="accountName"
										autoFocus
										value={draft}
										onChange={(e) => setDraft(e.target.value)}
										placeholder={t("settings.accounts.namePlaceholder")}
										className="h-8 text-xs"
										onKeyDown={(e) => {
											if (e.key === "Enter") {
												if (e.nativeEvent.isComposing) return;
												add(provider);
											}
											if (e.key === "Escape") {
												e.stopPropagation();
												setAdding(null);
											}
										}}
									/>
									<Button size="sm" className="h-8" disabled={submitting} onClick={() => add(provider)}>
										{t("common.add")}
									</Button>
								</div>
							)}

							{error?.provider === provider && (
								<p role="alert" className="text-xs break-all text-destructive">
									{error.message}
								</p>
							)}
						</>
					)}
					{embedded && local && (
						<>
							{!supportsStructuredChat(provider) && <p className="text-muted-foreground">{t("settings.agents.terminal")}</p>}
							{pool.length > 0 && (
								<Disclosure
									label={t("settings.accounts.toolServers")}
									open={tools === provider}
									onOpenChange={(open) => setTools(open ? provider : undefined)}
								>
									{tools === provider &&
										pool.map((a) => (
											<AccountServersRow key={a.id} account={a} others={pool.filter((other) => other.id !== a.id)} />
										))}
								</Disclosure>
							)}
							{cli.details(provider)}
						</>
					)}
				</Disclosure>
			</section>
		);
	}
	return (
		<>
			{!embedded && <PageTitle title={t("settings.accounts.title")} />}
			{recovery && <AccountRecoveryNotice recovery={recovery} />}
			<div className="flex min-w-0 flex-col gap-4" data-section="accounts">
				{embedded && (
					<>
						<div data-part="installed" className="flex flex-wrap items-center justify-between gap-2">
							<SectionTitle title={t("settings.agents.installed")} />
							<div className="flex items-center gap-2 [&_label]:sr-only">
								{rule.profiles.some((p) => p.kind !== "local") ? (
									<BackendServerSelect
										profiles={rule.profiles}
										value={rule.backendId}
										label={t("settings.recovery.server")}
										labelOf={rule.profileLabel}
										disabled={rule.saving}
										onChange={rule.setBackendId}
									/>
								) : (
									<span className="text-xs">{local ? t("common.backend.thisComputer") : rule.backendId}</span>
								)}
								{local && cli.recheck}
							</div>
						</div>
						{!opened && rule.error && <Alert>{rule.error}</Alert>}
						{local ? (
							<>
								<LaunchPermissions />
								<ProviderLaunchFeatures />
							</>
						) : (
							<p className="text-meta text-muted-foreground [overflow-wrap:anywhere]">
								{t("settings.agents.remoteDefaults", { computer: rule.server })}
							</p>
						)}
					</>
				)}
				<div data-section="providers" key={rule.backendId}>
					{offline ? (
						<Alert
							action={
								<Button size="sm" variant="outline" onClick={rule.retryFailed}>
									{t("settings.backends.remove.tryAgain")}
								</Button>
							}
						>
							{t("settings.agents.offline", { computer: rule.server })}
						</Alert>
					) : visible.map(renderProvider)}
					{!visible.length && (
						<p role="status" className="text-xs text-muted-foreground">
							{cli.scan === "loading"
								? t("common.checking")
								: cli.scan === "failed"
									? t("common.unverified")
									: t("settings.agents.empty")}
						</p>
					)}
				</div>
				{embedded && local && (
					<Disclosure
						label={t("settings.providers.install.title")}
						data-install-agents=""
						defaultOpen={target?.part === "install" || (!!initial && remaining.includes(initial))}
						summaryClassName="text-sm"
						bodyClassName="mt-2"
					>
						{remaining.map(renderProvider)}
						{cli.installers}
					</Disclosure>
				)}
			</div>
			{cli.dialog}
			{terminal.dialog}
		</>
	);
}
