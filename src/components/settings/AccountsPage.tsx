import { openUrl, revealItemInDir } from "@tauri-apps/plugin-opener";
import { ExternalLink, Folder, PenLine, Plus, Trash2, TriangleAlert } from "lucide-react";
import { Fragment, type ReactNode, useEffect, useMemo, useState } from "react";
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
import { agentAccountUsage, accountUsageSummary } from "@/lib/settings/agentAccountUsage";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { AccountServersRow } from "@/components/settings/AccountServersRow";
import { useAccountsPageState, useAccountFolders } from "@/components/settings/useAccountsPageState";
import { useSignInDialog } from "@/components/agents/useSignInDialog";
import { Alert } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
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
import { useBackendLoginRegistries } from "@/lib/agents/backendLoginRegistry";
import { signInTitle } from "@/lib/agents/chat/chatSignIn";
import type { CredentialProfileRecovery } from "@/lib/agents/credentialSwitchRecovery";
import { useLoginIdentity } from "@/lib/agents/loginIdentity";
import { providerSignIn } from "@/lib/agents/providerSignIn";
import {
	accountProviders,
	accountThroughDureFolderName,
	providerAccountDirectoryName,
	supportsAccounts,
	supportsStructuredChat,
	codexSignInHome,
} from "@/lib/agents/providers";
import { registryKeeps, directoryName, unlistedLoginAccounts } from "@/lib/agents/registeredLoginAccounts";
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
	issue?: string;
	onIdentity?: (id: string, out: boolean) => void;
	usage: ReactNode;
	/** Why the usage shown is not current, and what renews it. */
	usageNote?: { label: string; hint: string };
	/** Whether a launch on this computer finds the login signed in, as its
	 * backend observed it; null or absent when that is not known. */
	signedIn?: boolean | null;
	onSignIn: () => void;
	first?: boolean;
}

/** A row's identity line and trailing slot: who its login is signed in as
 *  and the login's usage, or, once the provider holds no login there or the
 *  backend found the one it holds refused, "Signed out" and a sign-in in
 *  place of the stale usage and its note. The active login says what that
 *  costs, since new agents start on it. */
function useAccountLoginParts(
	{ provider, account, name, issue, onIdentity, usage, usageNote, signedIn, onSignIn, first }: AccountLogin,
	active: boolean,
	items?: AccountMenuItems,
): {
	desc: ReactNode;
	trailing: ReactNode;
	usageNote?: AccountLogin["usageNote"];
	signInNote?: ReactNode;
	menu?: ReactNode;
} {
	const identity = useLoginIdentity(provider, account?.dir);
	const home = first ? undefined : codexSignInHome(provider, account?.dir);
	const refused = identity?.status === "unauthenticated";
	useEffect(() => {
		onIdentity?.(account?.id ?? `system:${provider}`, refused);
	}, [account?.id, provider, refused, onIdentity]);
	const signedOut = !issue && (refused || signedIn === false);
	const actions = useAccountActions(home, name, signedOut ? undefined : onSignIn, identity, items);
	const detail = [identity?.email, identity?.plan].filter(Boolean).join(" · ");
	if (issue) return { ...actions, desc: detail, trailing: <span className="text-xs text-status-warn">{issue}</span> };
	const reserve = !detail && actions.pending && !actions.signInNote;
	if (!signedOut)
		// On first open, hold the address slot until both reads finish.
		// A returning warning already reserves its own space.
		return {
			desc: reserve ? "\u00a0" : detail,
			trailing: usage,
			usageNote,
			...actions,
		};
	return {
		...actions,
		desc: active ? (
			<span className="whitespace-normal font-medium text-status-warn">{t("settings.accounts.activeSignedOut")}</span>
		) : (
			<>
				<span className="text-status-warn">{t("agents.status.signedOut")}</span>
				{detail && ` · ${detail}`}
			</>
		),
		trailing: (
			<Button
				type="button"
				size="xs"
				variant={active ? "default" : "outline"}
				className="shrink-0"
				aria-label={signInTitle(provider, name)}
				onClick={(event) => {
					// The row itself selects the account.
					event.stopPropagation();
					onSignIn();
				}}
			>
				{t("common.login")}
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
	const { desc, trailing, usageNote, signInNote, menu } = useAccountLoginParts(login, active, items);
	return (
		<div
			onClick={onSelect}
			className="grid w-full cursor-pointer grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-x-2 gap-y-1 py-1.5 outline-offset-2 @md:grid-cols-[auto_minmax(0,1fr)_minmax(0,auto)_auto]"
			role="radio"
			aria-checked={active}
			aria-label={login.name}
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
			<div className="min-w-0 [overflow-wrap:anywhere]">
				<div className="flex flex-wrap items-center gap-1.5 text-sm font-medium">
					{editor ?? <span>{login.name}</span>}
					{active && !editor && (
						<Badge size="sm" variant="secondary">
							{t("common.active")}
						</Badge>
					)}
				</div>
				{desc && <div className="text-xs text-muted-foreground">{desc}</div>}
			</div>
			<div className="col-start-2 flex min-w-0 justify-start @md:col-start-3 @md:justify-end">{trailing}</div>
			{/* Every row keeps the menu's column, so the usage column lines up. */}
			<span
				aria-hidden={menu ? undefined : true}
				className="col-start-3 row-start-1 flex h-5 @md:col-start-4 w-6 items-center justify-center"
				onClick={menu ? (e) => e.stopPropagation() : undefined}
			>
				{menu}
			</span>
			{(signInNote || usageNote || note) && (
				<div className="col-start-2 col-end-[-1] flex min-w-0 flex-col gap-1.5">
					{signInNote}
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
	target?: { route: string; label?: string; provider?: Provider; server?: string };
	recovery?: CredentialProfileRecovery;
	initialAddingProvider?: Provider;
}) {
	const {
		accounts: saved,
		skip,
		activeAccounts,
		addAccount,
		setActiveAccount,
		register,
		forget,
		agents,
	} = useAccountsPageState();
	const available = useAvailableProviders();
	const loginProviders = useMemo(accountProviders, []);
	const [opened, setOpened] = useState<Provider | undefined>(target?.provider);
	const rule = useAccountRecoverySettings({
		backendId: target?.server ?? "local",
		provider: opened,
		paused: !embedded || !opened,
	});
	const local = rule.backendId === "local";
	const { u5 } = useRecentUsage(saved, true);
	const { root, folders } = useAccountFolders(saved);
	const observed = useBackendLoginRegistries(rule.backendId ?? "local", local ? loginProviders : rule.supportedProviders, {
		open: true,
		observe: true,
	});
	const registry = useMemo(
		() =>
			(local ? [...observed] : []).map(([providerId, entry]) => ({
				...entry,
				providerId,
				agentRan: entry.agentRan ?? null,
			})),
		[observed, local],
	);
	const accounts = useMemo(
		() =>
			root
				? [
						...saved,
						...registry.flatMap((entry) =>
							unlistedLoginAccounts({ ...entry, provider: entry.providerId, accounts: saved, accountsRoot: root }).filter(
								(a) => !forget.some((queued) => queued.id === a.id && queued.provider === a.provider),
							),
						),
					]
				: saved,
		[root, saved, registry, forget],
	);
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
		void terminal.open(providerSignIn(provider, name, account, first));
	};

	const add = async (provider: Provider) => {
		const name = draft.trim();
		// create_account_dir는 같은 이름에 같은 디렉터리를 되돌려 준다 — 왕복 중에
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

	// A CLI login is only added to the app when a person acts on it.
	function adopt(a: AccountProfile) {
		const entry = registry.find((item) => item.providerId === a.provider);
		if (root && entry && !saved.some((item) => item.id === a.id)) register({ ...entry, accountsRoot: root });
	}

	const statusOf = (p: Provider) => cli.status(p).key;
	const listed = (p: Provider) =>
		cli.installed.includes(p) ||
		statusOf(p) === "installed" ||
		statusOf(p) === "unusable" ||
		accounts.some((a) => a.provider === p);
	const visible = !local ? rule.supportedProviders : embedded ? providers.filter(listed) : providers;
	const remaining = providers.filter((p) => !listed(p));
	const mixed = available.some((p) => skip[p]) && available.some((p) => PROVIDERS[p].skipPermFlag && !skip[p]);
	const initial =
		target?.provider ??
		providers.find((p) => target?.label === PROVIDERS[p].label) ??
		(target?.route === "accounts" &&
		(target.label === t("settings.accounts.rename") || target.label === t("settings.accounts.removeAccount"))
			? accounts[0]?.provider
			: undefined) ??
		(target?.route === "accounts" || target?.route === "providers"
			? (visible.find(supportsAccounts) ?? visible[0] ?? remaining[0])
			: undefined);

	function renderProvider(provider: Provider) {
		const manageable = supportsAccounts(provider);
		const activeId = activeAccounts[provider];
		const pool = local && manageable ? accounts.filter((a) => a.provider === provider) : [];
		const entry = observed.get(provider);
		const readings = local && entry ? appAccountReadings(provider, entry, pool) : undefined;
		const rows = pool
			.map((a) => {
				const reading = readings?.get(a.id);
				const use = agentAccountUsage(provider, a.id, nowSec, u5, reading);
				const generation = entry?.profiles.find((p) => p.referenceId === a.id)?.credentialGeneration;
				const missing =
					folders &&
					root &&
					a.dir.replace(/\\/g, "/").startsWith(`${root.replace(/\\/g, "/")}/`) &&
					!folders.has(directoryName(a) ?? "");
				const stale =
					generation &&
					agents.some(
						(agent) =>
							agent.provider === provider &&
							agentBackendProfileId(agent) === "local" &&
							agent.executionProfile?.kind === "credential_reference" &&
							agent.executionProfile.reference_id === a.id &&
							agent.executionProfile.credential_generation != null &&
							agent.executionProfile.credential_generation !== generation,
					);
				const issue = missing ? t("settings.agents.missing") : stale ? t("settings.agents.readded") : undefined;
				const blocked = !!issue || signedOut.has(a.id) || reading?.signedIn === false;
				return { a, reading, use, issue, blocked, group: blocked ? 1 : use?.full ? 2 : 0 };
			})
			.sort((a, b) => a.group - b.group || (a.use?.used ?? -1) - (b.use?.used ?? -1));
		const system = t("agents.account.defaultCli");
		const own = local && manageable ? agentAccountUsage(provider, undefined, nowSec, u5) : undefined;
		const next = pool.find((a) => a.id === activeId)?.name ?? system;
		const logins =
			!local && entry
				? registryLoginChoices(provider, entry).choices.map((choice) => ({
						blocked: choice.reading?.signedIn === false,
						use: agentAccountUsage(provider, choice.id, nowSec, null, choice.reading),
					}))
				: rows;
		const systemOut = local && !activeId && signedOut.has(`system:${provider}`);
		const attention = logins.filter((r) => r.blocked).length;
		const status = cli.status(provider);
		const shown =
			!embedded || (provider === initial && target?.label !== t("settings.providers.install.title")) || provider === adding;
		const isRule = rule.supportedProviders.includes(provider);
		const selected = isRule && provider === opened && rule.provider === provider;
		const summary = accountUsageSummary(logins, systemOut ? undefined : own);
		return (
			<section
				key={provider}
				data-provider={provider}
				data-destination={provider === initial ? "" : undefined}
				className="@container min-w-0 border-b border-border [&_details:not([open])>summary>svg]:rotate-0"
			>
				<Disclosure
					name={embedded ? "installed-provider" : undefined}
					defaultOpen={shown}
					onOpenChange={(open) => {
						if (open && isRule) setOpened(provider);
						else if (!open) setOpened((current) => (current === provider ? undefined : current));
					}}
					summaryClassName="py-3 [&>span]:flex-1 [&>span]:whitespace-normal [&>span]:overflow-visible"
					bodyClassName="mt-0 flex flex-col gap-3 pb-4"
					label={
						<span className="flex flex-wrap items-center gap-x-4 gap-y-1 [overflow-wrap:anywhere]">
							<span className="flex items-center gap-2 text-sm">
								<ProviderGlyph provider={provider} className="size-5 shrink-0" />
								<span>{PROVIDERS[provider].label}</span>
							</span>
							{embedded && (
								<>
									{local && manageable && (
										<span className="text-muted-foreground">
											{t("settings.agents.next")} · {next}
										</span>
									)}
									{systemOut && <span className="text-status-warn">{t("agents.status.signedOut")}</span>}
									{attention > 0 && (
										<span className="text-status-warn">{t("settings.agents.attention", { count: attention })}</span>
									)}
									{local && mixed && skip[provider] && <span>{t("agents.chat.permissionSkip")}</span>}
									{local && status.key === "unusable" && <span className="text-status-warn">{status.label}</span>}
									{summary && <span className="ml-auto text-muted-foreground">{summary}</span>}
								</>
							)}
						</span>
					}
				>
					{local && manageable && (
						<div role="radiogroup" aria-label={t("settings.agents.next")} className="flex flex-col">
							<span className="text-xs text-muted-foreground">{t("settings.agents.next")}</span>
							<AccountRow
								active={!activeId}
								login={{
									provider,
									name: system,
									onIdentity,
									usage: <AccountUsageSummary use={own} />,
									usageNote: own?.note,
									onSignIn: () => signIn(provider, system),
								}}
								onSelect={() => setActiveAccount(provider, undefined)}
							/>
							{rows.map(({ a, reading, use, issue }) => (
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
												usage: <AccountUsageSummary use={use} />,
												usageNote: use?.note,
												onSignIn: () => signIn(provider, a.name, a),
											}}
											onSelect={() => {
												adopt(a);
												setActiveAccount(provider, a.id);
											}}
											note={withoutAgentRuns.has(a.id) ? t("settings.accounts.noAgentRanYet") : undefined}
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
													<DropdownMenuItem
														onSelect={() => {
															adopt(a);
															setRenaming(a.id);
														}}
													>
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
													{(PROVIDERS[provider].accountsThroughDure || !registryKeeps(a, registry)) && (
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
									<AccountServersRow account={a} others={pool.filter((other) => other.id !== a.id)} />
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
						<RecoveryRule
							state={rule}
							expanded={!local || !!target?.server || target?.label === t("settings.recovery.continueAfterReset")}
						/>
					)}
					{local && manageable && (
						<>
							<Button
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
							{cli.details(provider)}
						</>
					)}
				</Disclosure>
			</section>
		);
	}
	const waiting = remaining.some((p) => statusOf(p) === "checking");
	const failed = remaining.some((p) => statusOf(p) === "unknown");
	return (
		<>
			{!embedded && <PageTitle title={t("settings.accounts.title")} />}
			{recovery && <AccountRecoveryNotice recovery={recovery} />}
			<div className="flex min-w-0 flex-col gap-4" data-section="accounts">
				{embedded && (
					<>
						<div className="flex flex-wrap items-center justify-between gap-2">
							<h3 className="text-sm font-medium">{local ? t("common.installed") : t("settings.accounts.title")}</h3>
							<div className="flex items-end gap-2">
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
						{local && (
							<>
								<LaunchPermissions />
								<ProviderLaunchFeatures />
							</>
						)}
					</>
				)}
				<div data-section="providers" key={rule.backendId}>
					{visible.map(renderProvider)}
					{!visible.length && (
						<p role="status" className="text-xs text-muted-foreground">
							{waiting ? t("common.checking") : failed ? t("common.unverified") : t("settings.agents.empty")}
						</p>
					)}
				</div>
				{embedded && local && (
					<Disclosure
						label={t("settings.providers.install.title")}
						data-install-agents=""
						defaultOpen={target?.label === t("settings.providers.install.title") || (!!initial && remaining.includes(initial))}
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
