// 설정 › AI 제공업체 계정 페이지 — SettingsDialog(god-file)에서 추출.
//
// 시안 2496:59514 개편: 페이지를 감싸던 720px 카드를 걷어내고, 제공업체마다
// 헤더 한 줄(아이콘 · 이름 · 오른쪽 "계정 추가")과 hairline 구분선으로 나눈다.
// 헤더 오른쪽의 활성 계정 알약과 "계정 / 새 계정은 여기에 추가됩니다." 줄은
// 없앴다 — 어느 계정이 활성인지는 아래 목록의 "활성" 배지가 이미 말하고,
// 빈 상태 안내는 카드 본문과 같은 말을 두 번 하고 있었다.

import { openUrl, revealItemInDir } from "@tauri-apps/plugin-opener";
import {
	ExternalLink,
	Folder,
	PenLine,
	Plus,
	Trash2,
	TriangleAlert,
} from "lucide-react";
import { Fragment, type ReactNode, useMemo, useState } from "react";
import { ProviderGlyph } from "@/components/agents/ProviderLogo";
import { type AccountMenuItems, useAccountActions } from "@/components/settings/AccountActions";
import { AccountNameEditor } from "@/components/settings/AccountNameEditor";
import { PageTitle } from "@/components/settings/PageTitle";
import { SettingsSection } from "@/components/settings/SettingsSection";
import { AccountServersRow } from "@/components/settings/AccountServersRow";
import { useAccountsPageState } from "@/components/settings/useAccountsPageState";
import { useSignInDialog } from "@/components/agents/useSignInDialog";
import { Alert } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import {
	DropdownMenuItem,
	DropdownMenuLabel,
	DropdownMenuSeparator,
} from "@/components/ui/dropdown-menu";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import { Input } from "@/components/ui/input";
import { Separator } from "@/components/ui/separator";
import { Titled } from "@/components/ui/tooltip";
import { useOnShown } from "@/components/usage/useOnShown";
import { useRecentUsage } from "@/components/usage/useRecentUsage";
import { accountsWithoutAgentRuns } from "@/lib/agents/accountAgentRuns";
import { appAccountReadings } from "@/lib/agents/agentAccountChoices";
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
	codexSignInHome,
} from "@/lib/agents/providers";
import { useRegisteredAccountSync } from "@/lib/agents/registeredAccountSync";
import { registryKeeps } from "@/lib/agents/registeredLoginAccounts";
import { currentLang, t } from "@/lib/i18n";
import { createAccountDir } from "@/lib/ipc";
import { showToast } from "@/lib/toast";
import {
	type AccountUsageMeter,
	providerAccountMeter,
	supportsProviderAccountMeter,
} from "@/lib/usage/accountUsageMeter";
import {
	CHECKED_PROVIDERS,
	readsDefaultLogin,
} from "@/lib/usage/accountUsageProfiles";
import {
	accountLimitLines,
	uncheckedUsageNote,
	usageDurationLabel,
} from "@/lib/usage/usageLabels";
import { cn } from "@/lib/utils";
import { type AccountProfile, PROVIDERS, type Provider } from "@/types";

/** One window of the summary: what it is and when it resets, then its use,
 *  left blank once it reset with no reading since. It keeps its full width;
 *  the identity line beside it gives way instead. */
function AccountUsageLine({
	label,
	pct,
	dataSlot,
}: {
	label: string;
	pct: number | null;
	dataSlot: string;
}) {
	return (
		<div
			data-slot={dataSlot}
			className="grid grid-cols-[auto_2.5rem] items-center gap-2 text-right whitespace-nowrap"
		>
			<span className="text-meta text-muted-foreground">{label}</span>
			<span className="font-mono text-xs text-foreground tabular-nums">
				{pct != null && `${Math.round(pct)}%`}
			</span>
		</div>
	);
}

/** The account's general limit, then each separate limit in use beside it
 * (a model's own weekly window), one line each. A window that reset with no
 * reading since says when it reset. */
function AccountUsageSummary({
	meter,
	nowSec,
}: {
	meter: AccountUsageMeter | null | undefined;
	nowSec: number;
}) {
	if (meter === undefined) {
		return (
			<span
				aria-hidden="true"
				className="w-10 shrink-0 text-right font-mono text-xs text-muted-foreground"
			>
				—
			</span>
		);
	}
	const lines =
		meter &&
		accountLimitLines(
			meter,
			t("usage.limit.another"),
			nowSec,
			currentLang(),
		);
	const separate = lines?.separate ?? [];
	const general =
		meter?.pct != null && meter.window != null
			? (() => {
					const reset = usageDurationLabel(meter.resetLabel);
					const windowLabel =
						meter.window === "weekly"
							? t("usage.window.weekly")
							: t("usage.window.fiveHour");
					return {
						label: reset
							? `${windowLabel} · ${t("usage.reset.inlineShort", { reset })}`
							: windowLabel,
						pct: meter.pct,
					};
				})()
			: lines?.generalReset;
	if (!general && separate.length === 0) {
		return (
			<span className="shrink-0 text-right text-meta whitespace-nowrap text-muted-foreground">
				{t("usage.status.noneObserved")}
			</span>
		);
	}
	return (
		<div className="flex shrink-0 flex-col items-end gap-0.5">
			{general && (
				<AccountUsageLine
					label={general.label}
					pct={general.pct}
					dataSlot="account-usage-summary"
				/>
			)}
			{separate.map((limit) => (
				<AccountUsageLine
					key={limit.id}
					label={limit.label}
					pct={limit.pct}
					dataSlot="account-usage-separate-limit"
				/>
			))}
		</div>
	);
}

/** The login a row stands for: an account profile, or the provider's default
 *  login without `account`. */
interface AccountLogin {
	provider: Provider;
	account?: AccountProfile;
	/** The row's name, which titles its sign-in pane. */
	name: string;
	/** Shown when the login names no email or plan. */
	fallback?: string;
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
	{
		provider,
		account,
		name,
		fallback,
		usage,
		usageNote,
		signedIn,
		onSignIn,
		first,
	}: AccountLogin,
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
	const signedOut = identity?.status === "unauthenticated" || signedIn === false;
	const actions = useAccountActions(home, name, signedOut ? undefined : onSignIn, identity, items);
	const detail =
		[identity?.email, identity?.plan].filter(Boolean).join(" · ") || fallback;
	// A row that always has this line keeps it blank until its login is read.
	const reserve = identity === undefined && fallback
		? true
		: !detail && actions.pending && !actions.signInNote;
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
			<span className="whitespace-normal font-medium text-status-warn">
				{t("settings.accounts.activeSignedOut")}
			</span>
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
function AccountNote({
	slot,
	text,
	hint,
}: {
	slot: string;
	text: string;
	hint?: string;
}) {
	return (
		<Titled title={hint}>
			<p data-slot={slot} className="w-full text-meta text-muted-foreground">
				{text}
			</p>
		</Titled>
	);
}

/** The provider's default login while no managed account exists. */
function AccountCard({
	active,
	login,
}: {
	active: boolean;
	login: AccountLogin;
}) {
	const { desc, trailing, usageNote, signInNote, menu } = useAccountLoginParts(login, active);
	return (
		<Card className="flex w-full flex-wrap items-center gap-x-3 gap-y-1.5 rounded-[11px]">
			<div className="flex min-w-0 flex-1 flex-col gap-1.5">
				<div className="flex items-center gap-2">
					<span className="text-sm font-medium text-foreground">
						{login.name}
					</span>
					{active && (
						<Badge size="sm" variant="secondary">
							{t("common.active")}
						</Badge>
					)}
				</div>
				{desc && (
					<div className="truncate text-xs text-muted-foreground">{desc}</div>
				)}
			</div>
			{trailing}
			{menu}
			{signInNote}
			{usageNote && (
				<AccountNote
					slot="account-usage-note"
					text={usageNote.label}
					hint={usageNote.hint}
				/>
			)}
		</Card>
	);
}

/** 계정 목록 행 (관리 계정이 하나라도 있을 때) — 라디오로 활성 계정을 고른다 */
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
	/** 이름 변경 중이면 제목 자리에 대신 렌더된다 */
	editor?: ReactNode;
}) {
	const { desc, trailing, usageNote, signInNote, menu } = useAccountLoginParts(login, active, items);
	return (
		<div
			onClick={onSelect}
			className="grid w-full cursor-pointer grid-cols-[auto_minmax(0,1fr)_auto_auto] items-start gap-x-3 gap-y-1.5"
			role="radio"
			aria-checked={active}
		>
			{/* 두 줄 전체가 아니라 제목 줄(20px) 기준으로 라디오를 맞춘다 */}
			<span className="flex h-5 shrink-0 items-center">
				<span
					className={cn(
						"flex size-4 items-center justify-center rounded-full border bg-input/30 shadow-xs",
						active ? "border-primary" : "border-border",
					)}
				>
					{active && <span className="size-2 rounded-full bg-primary" />}
				</span>
			</span>
			<div className="flex min-w-0 flex-col gap-1.5">
				{/* 제목 줄 높이를 20px(text-sm leading-normal)로 고정한다.
				    이름 변경 인풋이 들어와도 행 높이가 변하지 않게 하기 위함. */}
				<div className="flex h-5 w-full items-center gap-2">
					{editor ?? (
						<>
							<span className="text-sm font-medium text-foreground">
								{login.name}
							</span>
							{active && (
								<Badge size="sm" variant="secondary">
									{t("common.active")}
								</Badge>
							)}
						</>
					)}
				</div>
				{desc && (
					<div className="w-full truncate text-xs text-muted-foreground">
						{desc}
					</div>
				)}
			</div>
			{trailing}
			{/* Every row keeps the menu's column, so the usage column lines up. */}
			<span
				aria-hidden={menu ? undefined : true}
				className="col-start-4 flex h-5 w-6 items-center justify-center"
				onClick={menu ? (e) => e.stopPropagation() : undefined}
			>
				{menu}
			</span>
			{(signInNote || usageNote || note) && (
				<div className="col-start-2 col-end-5 flex min-w-0 flex-col gap-1.5">
					{signInNote}
					{usageNote && (
						<AccountNote
							slot="account-usage-note"
							text={usageNote.label}
							hint={usageNote.hint}
						/>
					)}
					{note && <AccountNote slot="account-note" text={note} />}
				</div>
			)}
		</div>
	);
}

function AccountRecoveryNotice({
	recovery,
}: {
	recovery: CredentialProfileRecovery;
}) {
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

/** AI 제공업체 계정 페이지 (디자인 상세) */
export function AccountsPage({
	embedded,
	recovery,
	initialAddingProvider,
}: {
	embedded?: boolean;
	recovery?: CredentialProfileRecovery;
	initialAddingProvider?: Provider;
}) {
	const {
		accounts,
		activeAccounts,
		addAccount,
		setActiveAccount,
	} = useAccountsPageState();
	const { u5, checkWhenBehind } = useRecentUsage(accounts);
	useOnShown(() => void checkWhenBehind(CHECKED_PROVIDERS), "accounts");
	// Opening the page lists the logins registered from the CLI too.
	const registry = useRegisteredAccountSync();
	const withoutAgentRuns = useMemo(
		() => accountsWithoutAgentRuns(registry ?? [], accounts),
		[registry, accounts],
	);
	// What this computer's backend observed of each login when the page
	// opened, as `dure accounts list` and the Add agent dialog read it.
	const loginProviders = useMemo(accountProviders, []);
	const observed = useBackendLoginRegistries("local", loginProviders, {
		open: true,
		observe: true,
	});
	const readings = useMemo(
		() =>
			new Map(
				[...observed].flatMap(([provider, logins]) => [
					...appAccountReadings(provider, logins, accounts),
				]),
			),
		[observed, accounts],
	);
	// 계정 분리를 지원하는 셋만 보여주면 설치해 둔 나머지 제공업체는 이 화면에
	// 아예 없는 것처럼 보인다 — 어떤 로그인으로 도는지 여기서 확인할 수 없으니
	// "인식이 안 된다"로 읽힌다. useAvailableProviders는 core 셋을 항상 포함하고
	// 나머지는 설치가 감지된 것만 주므로, 계정을 가진 제공업체가 감지 실패로
	// 사라지는 경우도 없다(계정을 가질 수 있는 셋이 곧 core 셋이다).
	const available = useAvailableProviders();
	// A provider whose accounts exist stays listed when it isn't detected or
	// offered in this interface mode: this page alone renames, switches and
	// removes them.
	const providers = useMemo(
		() => [
			...available,
			...accountProviders().filter(
				(provider) =>
					!available.includes(provider) &&
					accounts.some((account) => account.provider === provider),
			),
		],
		[available, accounts],
	);
	const [adding, setAdding] = useState<Provider | null>(
		recovery?.provider ??
			(initialAddingProvider && supportsAccounts(initialAddingProvider)
				? initialAddingProvider
				: null),
	);
	const [draft, setDraft] = useState(recovery?.suggestedName ?? "");
	// 오류는 제공업체를 달고 다닌다 — 폼이 닫힌 뒤(로그인 pane 생성 실패)에도
	// 보여야 하고, 다른 제공업체의 폼 아래에 남의 실패가 붙으면 안 된다.
	const [error, setError] = useState<{
		provider: Provider;
		message: string;
	} | null>(null);
	const [submitting, setSubmitting] = useState(false);
	const [renaming, setRenaming] = useState<string | null>(null);
	/** Account id awaiting in-place removal confirmation (SOUL §6). */
	const [confirmingRemoveId, setConfirmingRemoveId] = useState<string | null>(
		null,
	);
	/** Accounts whose confirmed removal is under way: their rows wait. */
	const [removing, setRemoving] = useState<ReadonlySet<string>>(new Set());
	const nowSec = Date.now() / 1000;

	const accountUsage = (
		provider: Provider,
		id: string | undefined,
		dir: string | undefined,
	): Pick<AccountLogin, "usage" | "usageNote"> => {
		// The person's own Antigravity login is never read, so its row has no
		// usage line rather than one that says nothing was observed.
		if (!supportsProviderAccountMeter(provider) || (!id && !readsDefaultLogin(provider)))
			return { usage: null };
		const meter = u5
			? providerAccountMeter(provider, u5, id, dir, nowSec)
			: undefined;
		return {
			usage: <AccountUsageSummary meter={meter} nowSec={nowSec} />,
			usageNote: meter?.unchecked
				? uncheckedUsageNote(meter.unchecked, nowSec, currentLang())
				: undefined,
		};
	};

	const terminal = useSignInDialog();
	const [newAccountId, setNewAccountId] = useState<string>();
	const signIn = (
		provider: Provider,
		name: string,
		account?: AccountProfile,
		first = false,
	) => {
		setNewAccountId(first ? account?.id : undefined);
		void terminal.open(providerSignIn(provider, name, account, first));
	};

	const loginFor = (
		provider: Provider,
		name: string,
		{ account, fallback }: { account?: AccountProfile; fallback?: string },
	): AccountLogin => ({
		provider,
		account,
		name,
		fallback,
		first: !!account && account.id === newAccountId && !!terminal.dialog,
		...accountUsage(provider, account?.id, account?.dir),
		signedIn: account && readings.get(account.id)?.signedIn,
		onSignIn: () => signIn(provider, name, account),
	});

	const add = async (provider: Provider) => {
		const name = draft.trim();
		// create_account_dir는 같은 이름에 같은 디렉터리를 되돌려 준다 — 왕복 중에
		// 한 번 더 누르면 같은 자격 증명을 가리키는 계정이 둘 생긴다.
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
							.map((a) =>
								providerAccountDirectoryName(a).slice(provider.length + 1),
							),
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

	return (
		<>
			{embedded ? <p className="text-sm text-muted-foreground">{t("settings.accounts.description")}</p> : (
				<PageTitle title={t("settings.accounts.title")} desc={t("settings.accounts.description")} />
			)}
			{recovery && <AccountRecoveryNotice recovery={recovery} />}
			<div className="flex w-full flex-col">
				{providers.map((provider, idx) => {
					const activeId = activeAccounts[provider];
					// 계정 분리는 검증된 per-process adapter가 있는 제공업체만 지원한다.
					// 나머지는 추가할 대상이 없으므로 버튼 대신 지금 무엇으로 도는지를
					// 알약으로 말한다(시안 2496:59572의 Gemini·OpenCode Go 자리).
					const manageable = supportsAccounts(provider);
					// 계정 목록을 그리는 섹션에서만 훑는다 — 설치된 CLI가 늘수록 매
					// 렌더에 버려질 필터가 섹션 수만큼 늘어난다.
					const pool = manageable
						? accounts.filter((a) => a.provider === provider)
						: [];
					return (
						<SettingsSection key={provider} first={idx === 0} className="gap-4">
							<div className="flex flex-col gap-3">
								{/* items-start: 설명이 두 줄로 늘어나도 버튼은 첫 줄에 붙어 있는다 */}
								<div className="flex w-full items-start gap-3">
									<div className="flex min-w-px flex-1 flex-col gap-1">
										<div className="flex items-center gap-1.5">
											{/* 20 beside a 14px medium title: the 24 read as a badge, not a
											    glyph (owner report 2026-09-14). */}
											<ProviderGlyph
												provider={provider}
												className="size-5 shrink-0"
											/>
											<span className="text-sm font-medium text-foreground">
												{PROVIDERS[provider].label}
											</span>
										</div>
										<p className="max-w-[600px] text-xs text-muted-foreground">
											{manageable
												? t("settings.accounts.separationSupported")
												: // Its accounts run only through Dure's POSIX launcher.
													PROVIDERS[provider].accountsThroughDure
													? t("settings.accounts.separationNeedsPosix", {
															label: PROVIDERS[provider].label,
														})
													: t("settings.accounts.separationUnsupported")}
										</p>
									</div>
									{manageable ? (
										<Button
											variant="outline"
											size="sm"
											className="h-8 shrink-0"
											onClick={() => {
												setDraft("");
												setError(null);
												setAdding((p) => (p === provider ? null : provider));
											}}
										>
											<Plus className="size-3" /> {t("settings.accounts.add")}
										</Button>
									) : (
										<span className="shrink-0 rounded-full border border-border px-2.5 py-0.5 text-[10.5px] text-muted-foreground">
											{t("common.systemDefault")}
										</span>
									)}
								</div>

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
													// 한글 조합을 확정하는 Enter는 제출이 아니다
													if (e.nativeEvent.isComposing) return;
													add(provider);
												}
												if (e.key === "Escape") {
													// 위로 새면 설정 모달 자체가 닫힌다
													e.stopPropagation();
													setAdding(null);
												}
											}}
										/>
										<Button
											size="sm"
											className="h-8"
											disabled={submitting}
											onClick={() => add(provider)}
										>
											{t("common.add")}
										</Button>
									</div>
								)}

								{/* 실패한 섹션 안에 붙인다 — 페이지 맨 끝에 두면 어느 제공업체에서 난
								    오류인지 읽히지 않는다. 폼 밖에 두는 건 로그인 pane 생성이 실패하면
								    폼이 이미 닫힌 뒤에 오류가 오기 때문이다. */}
								{error?.provider === provider && (
									<p
										role="alert"
										className="text-xs break-all text-destructive"
									>
										{error.message}
									</p>
								)}
							</div>

							{manageable &&
								(pool.length === 0 ? (
									// 관리 계정이 없으면 고를 대상이 이것뿐이라 안내 카드로 둔다.
									<AccountCard
										active={!activeId}
										login={loginFor(provider, t("common.systemDefault"), {
											fallback: t("settings.accounts.systemLoginUntilManaged", {
												label: PROVIDERS[provider].label,
											}),
										})}
									/>
								) : (
									<Card
										role="radiogroup"
										className="flex w-full flex-col gap-3 rounded-[11px]"
									>
										<AccountRow
											active={!activeId}
											login={loginFor(provider, t("common.systemDefault"), {
												fallback: t("settings.accounts.systemLoginLabel", {
													label: PROVIDERS[provider].label,
												}),
											})}
											onSelect={() => setActiveAccount(provider, undefined)}
										/>
										{pool.map((a) => (
											<Fragment key={a.id}>
												<Separator />
												{confirmingRemoveId === a.id || removing.has(a.id) ? (
													<InlineConfirmRow
														question={[
															t(
																PROVIDERS[provider].accountsThroughDure
																	? "settings.accounts.removeSignedInConfirm"
																	: "settings.accounts.removeConfirm",
																{ name: a.name },
															),
															accountInRecovery(a, registry) &&
																t("settings.accounts.removeLeavesRecovery"),
														]
															.filter(Boolean)
															.join(" ")}
														wholeQuestion={accountInRecovery(a, registry)}
														confirmLabel={t(
															removing.has(a.id)
																? "common.removing"
																: "settings.accounts.removeConfirmLabel",
														)}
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
													login={loginFor(provider, a.name, { account: a })}
													onSelect={() => setActiveAccount(provider, a.id)}
													note={
														withoutAgentRuns.has(a.id)
															? t("settings.accounts.noAgentRanYet")
															: undefined
													}
													editor={
														renaming === a.id ? (
															<AccountNameEditor
																account={a}
																onClose={() => setRenaming(null)}
																setError={setError}
															/>
														) : undefined
													}
													items={(signIn) => (
														<>
															{/* The profile folder: a value to check or open,
															    not a line every row needs. */}
															<DropdownMenuLabel
																data-selectable
																title={a.dir}
																className="truncate text-meta font-normal text-muted-foreground"
															>
																{a.dir}
															</DropdownMenuLabel>
															<DropdownMenuItem
																onSelect={() => {
																	void revealItemInDir(a.dir).catch(() =>
																		showToast(t("common.openFailedPathMissing")),
																	);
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
																		const url =
																			PROVIDERS[provider].accountUrl;
																		if (url) openUrl(url).catch(() => {});
																	}}
																>
																	<ExternalLink />
																	{t("settings.accounts.openAccountPage")}
																</DropdownMenuItem>
															)}
															{signIn}
															{/* A login the backend still lists for the CLI
															    would come back on the next sync, unless
															    removing it also removes it there. */}
															{(PROVIDERS[provider].accountsThroughDure ||
																!registryKeeps(a, registry)) && (
																<>
																	<DropdownMenuSeparator />
																	<DropdownMenuItem
																		variant="destructive"
																		onSelect={() => setConfirmingRemoveId(a.id)}
																	>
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
												<AccountServersRow
													account={a}
													others={pool.filter((other) => other.id !== a.id)}
												/>
											</Fragment>
										))}
									</Card>
								))}
						</SettingsSection>
					);
				})}
			</div>
			{terminal.dialog}
		</>
	);
}
