import { isActiveProvider, isShutdownProvider } from "@/lib/agents/providerCatalog";
import { supportsSkipPermissions } from "@/lib/agents/providerPermissions";
import { openUrl, revealItemInDir } from "@tauri-apps/plugin-opener";
import { ExternalLink, Folder, PenLine, Plus, Trash2, TriangleAlert } from "lucide-react";
import { Fragment, useMemo, useState } from "react";
import { ProviderGlyph } from "@/components/agents/ProviderLogo";
import { AccountKeepControl, useAccountKeepItem } from "./AccountKeepRow";
import { AccountNameEditor } from "@/components/settings/AccountNameEditor";
import { type AccountLogin, AccountRow } from "@/components/settings/AccountRow";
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
import { GEMINI_PROVIDER } from "@/lib/agents/geminiExtension";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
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
import { useOnShown } from "@/components/usage/useOnShown";
import type { AgentPart } from "@/lib/settings/settingsNavigation";
import { refreshBackendLogins } from "@/lib/agents/backendLoginRegistry";
import type { CredentialProfileRecovery } from "@/lib/agents/credentialSwitchRecovery";
import { antigravitySetup, providerSignIn } from "@/lib/agents/providerSignIn";
import {
	accountProviders,
	accountThroughDureFolderName,
	providerAccountDirectoryName,
	supportsAccounts,
	supportsLimitResetContinuation,
	supportsStructuredChat,
} from "@/lib/agents/providers";
import { accountCheckWords } from "@/lib/agents/ownLoginCause";
import { keepsToSystemLogin } from "@/lib/agents/windowsLimits";
import { registryKeeps, directoryName, loginReferenceIds } from "@/lib/agents/registeredLoginAccounts";
import { t } from "@/lib/i18n";
import { createAccountDir } from "@/lib/ipc";
import { showToast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import { WholeWords } from "@/components/ui/whole-words";
import { type AccountProfile, PROVIDERS, type Provider } from "@/types";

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
	const keepItem = useAccountKeepItem();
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
	const withoutAgentRuns = accountsWithoutAgentRuns(registry, accounts);
	const providers = [...new Set([...available, ...accounts.map((a) => a.provider)])].filter(isActiveProvider);
	const cli = useProviderDetails(providers, !!embedded && local, rule.backendId);
	const endedAccounts = [...new Set(accounts.map((a) => a.provider).filter(isShutdownProvider))];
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
			const said = String(e);
			const [check] = said.split(":", 1);
			// Every other refusal names what is in the way.
			const words = check === "credential_changeable_by_others" && accountCheckWords(check);
			setError({ provider, message: words || said });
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
	const listedProviders = local ? [...installed, ...endedAccounts] : rule.supportedProviders;
	const showGemini = cli.geminiMissing || (opened === GEMINI_PROVIDER && cli.geminiInstalled);
	const visible: readonly Provider[] = showGemini && !listedProviders.includes(GEMINI_PROVIDER)
		? [...listedProviders, GEMINI_PROVIDER] : listedProviders;
	const accountsTarget = target?.route === "accounts" || target?.route === "providers";
	const destinations = target?.server && target.server !== "local" ? rule.supportedProviders : installed;
	const remaining = providers.filter((p) => !listed(p) && !(showGemini && p === GEMINI_PROVIDER));
	const skippable = available.filter(supportsSkipPermissions);
	const mixed = skippable.some((p) => skip[p]) && skippable.some((p) => !skip[p]);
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
		const ended = isShutdownProvider(provider);
		const systemLoginOnly = local && keepsToSystemLogin(provider);
		const manageable = ended || supportsAccounts(provider);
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
		const systemOut = local && manageable && !active && signedOut.has(`system:${provider}`);
		const attention = accountAttention(logins, systemOut);
		const shown = !embedded || opened === provider;
		const selected = rule.supportedProviders.includes(provider) && opened === provider;
		const notices = local && !ended ? cli.attention(provider) : [];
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
									{local && manageable && !ended && (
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
					{provider === GEMINI_PROVIDER && cli.geminiExtension}
					{local && manageable && (
						<div data-part="next" role={ended ? undefined : "radiogroup"} aria-label={ended ? undefined : t("settings.agents.next")} className="flex flex-col">
							{!ended && (
								<>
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
										items={
											keepItem("local", provider, "default") &&
											((signIn) => (
												<>
													{keepItem("local", provider, "default")}
													{signIn}
												</>
											))
										}
									/>
									<AccountKeepControl
										profileId="local"
										providerId={provider}
										accountId="default"
									/>
								</>
							)}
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
									) : ended ? (
										<div className="flex items-center justify-between gap-2 py-2">
											<span>{a.name}</span>
											<Button variant="outline" size="xs" onClick={() => setConfirmingRemoveId(a.id)}>
												{t(PROVIDERS[provider].accountsThroughDure ? "settings.accounts.removeAccount" : "settings.accounts.removeFromApp")}
											</Button>
										</div>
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
													{keepItem("local", provider, a.id)}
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
									{!ended &&
										!removing.has(a.id) &&
										confirmingRemoveId !== a.id && (
											<AccountKeepControl
												profileId="local"
												providerId={provider}
												accountId={a.id}
											/>
										)}
								</Fragment>
							))}
						</div>
					)}
					{ended && error?.provider === provider && <Alert>{error.message}</Alert>}
					{local && !manageable && (
						<span>
							<span>{system}</span>
							{!keepsToSystemLogin(provider) && <> · {t("settings.accounts.separationUnsupported")}</>}
						</span>
					)}
					{embedded && !ended && selected && (
						<RecoveryRule state={rule} expanded={!local || !!target?.server || target?.part === "reset"} />
					)}
					{local && manageable && !ended && !systemLoginOnly && (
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
					{embedded && local && !ended && (
						<>
							{!supportsStructuredChat(provider) && <p className="text-muted-foreground">{t("settings.agents.terminal")}</p>}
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
				{local && detectDesktopPlatform() === "windows" && (
					<p className="text-sm text-muted-foreground">
						<WholeWords text={t("settings.accounts.oneSignInOnWindows")} />
					</p>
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
