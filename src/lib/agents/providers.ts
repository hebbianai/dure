import { providerShutdownMessage, requireActiveProvider } from "@/lib/agents/startStepFailure";
import {
	ProviderCredentialUnsupportedError,
	providerCredentialCapability,
	providerSupportsAccountProfiles,
} from "@/lib/agents/providerCredentials";
import {
	agentCredentialReferenceId,
	loginAccount,
} from "@/lib/agents/agentLaunchCredential";
import { directoryName } from "@/lib/agents/registeredLoginAccounts";
import {
	ACTIVE_PROVIDER_IDS,
	isActiveProvider,
	PROVIDER_IDS,
	PROVIDERS,
} from "@/lib/agents/providerCatalog";
import defaultLaunchArguments from "@/contracts/generated/providerDefaultLaunchArguments.json";
import { shellQuote, utf16LeBase64 } from "@/lib/platform/shell";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import { useStore } from "@/store";
import type { AccountProfile, Agent, Provider, ProviderSpec } from "@/types";

export { ACTIVE_PROVIDER_IDS, PROVIDER_IDS };

export {
	ProviderCredentialUnsupportedError,
	providerCredentialCapability,
	providerSupportsAccountProfiles,
} from "@/lib/agents/providerCredentials";
export {
	providerFromCommand,
	providerFromLegacyLaunchCommand,
} from "@/lib/agents/providerIdentity";

function spec(provider: Provider): ProviderSpec {
  return PROVIDERS[provider];
}

/** 계정 분리를 지원하는 프로바이더 — 검증된 per-process adapter(alias 또는
 *  overlay)가 있는 것만. */
export function supportsAccounts(provider: Provider): boolean {
	return providerSupportsAccountProfiles(provider);
}

export function supportsStructuredChat(provider: Provider): boolean {
	return spec(provider).structuredChat === true;
}

/** Whether the app changes this provider's agent runtimes through the backend
 * that owns them: one with Chat, and one whose accounts reach it only through
 * Dure, since only the backend can let its accounts share a conversation. */
export function supportsBackendRuntime(provider: Provider): boolean {
	return supportsStructuredChat(provider) || spec(provider).accountsThroughDure === true;
}

/** Whether automatic recovery may move this provider's agents to another
 * account. Antigravity limits each group of models on its own, so no reading
 * ranks its accounts: its agents wait where they are. */
export function recoveryMovesAccounts(provider: Provider): boolean {
	return spec(provider).accountsThroughDure !== true;
}

/** Whether a Chat turn refused at this provider's usage limit can continue
 * once after the reset its runtime reported. */
export function supportsLimitResetContinuation(provider: Provider): boolean {
	return spec(provider).limitResetContinuation === true;
}

/** 계정 UI(추가·전환·로그인)에 노출할 프로바이더. */
export function accountProviders(): Provider[] {
  return ACTIVE_PROVIDER_IDS.filter(supportsAccounts);
}

/** 활성 계정 프로필 (없으면 기본 계정 = 프로필 미지정) */
export function activeAccount(provider: Provider): AccountProfile | undefined {
	if (!supportsAccounts(provider)) return undefined;
  const st = useStore.getState();
  const id = st.activeAccounts[provider];
  return st.accounts.find((a) => a.id === id && a.provider === provider);
}

/** Resolve the account committed to an Agent runtime. Runtime-owned profile or
 * binding facts never fall back to a later global selection; only unlaunched
 * legacy records without runtime authority inherit the provider default.
 * `serverLogins`: as in `loginAccount`. */
export function agentAccount(
  agent: Pick<
    Agent,
    | "provider"
    | "executionProfile"
    | "interactionProfile"
    | "runtimeBinding"
    | "accountId"
    | "credentialId"
  >,
	serverLogins: boolean,
): AccountProfile | undefined {
  if (!supportsAccounts(agent.provider)) {
    if (agentCredentialReferenceId(agent)) {
      throw new ProviderCredentialUnsupportedError(agent.provider);
    }
    return undefined;
  }
	const referenceId = agentCredentialReferenceId(agent);
	if (referenceId) {
		return loginAccount(
			agent.provider,
			referenceId,
			useStore.getState().accounts,
			serverLogins,
		);
	}
  if (
    agent.executionProfile !== undefined ||
    agent.interactionProfile !== undefined ||
    agent.runtimeBinding?.runtime === "hmux_managed_v1" ||
    agent.accountId === null
  ) {
    return undefined;
  }
  if (agent.accountId === undefined) return activeAccount(agent.provider);
  return useStore
    .getState()
    .accounts.find((a) => a.id === agent.accountId && a.provider === agent.provider,
		);
}

/** Provider-scoped account-directory leaf shared by backend registration and
 * remote provisioning. This never exposes or accepts the absolute path. */
export function providerAccountDirectoryName(
  account: Pick<AccountProfile, "provider" | "dir">,
): string {
  const slug = directoryName(account) ?? account.provider;
  if (
    !slug.startsWith(`${account.provider}-`) ||
    !/^[A-Za-z0-9_-]+$/.test(slug)
  ) {
    throw new Error(
      "remote_credential_directory_untrusted: account profile has an unsafe provider slug",
    );
  }
  return slug;
}

/** A profile directory on an SSH Host, from its home. */
export function remoteProfileDirectory(directoryName: string): string {
  return `.dure/accounts/${directoryName}`;
}

export function remoteAccountDir(account: AccountProfile): string {
  return remoteProfileDirectory(providerAccountDirectoryName(account));
}

/** A provider whose accounts reach it only through Dure (`accountsThroughDure`)
 * was asked to run on an account from a shell command, which would start it
 * on the person's own login instead. */
export class ProviderAccountThroughDureError extends Error {
	readonly code = "provider_account_through_dure";

	constructor(readonly provider: Provider) {
		super(
			`${spec(provider).label} accounts start only through Dure on the account's own host`,
		);
		this.name = "ProviderAccountThroughDureError";
	}
}

/** 원격 명령 앞에 붙일 계정 env. Profile provisioning is a separate
 * backend preflight and must complete before this command is launched. */
function remoteAccountPrefix(
	provider: Provider,
	account?: AccountProfile,
): string {
  const providerSpec = spec(provider);
  const env = providerSpec.configEnv;
  if (!account || !env) return "";
  if (providerSpec.accountsThroughDure) {
    throw new ProviderAccountThroughDureError(provider);
  }
  const base = `$HOME/${remoteAccountDir(account)}`;
  const dir = `"${base}"`;
  if (
    providerCredentialCapability(provider).credentialSelection ===
    "per_process_credential_overlay"
  ) {
    const sharedState = providerSpec.accountSharedStateEnv
      ? ` ${providerSpec.accountSharedStateEnv}`
      : "";
    return `env ${env}=${dir}${sharedState} `;
  }
  return `mkdir -p ${dir} && ${env}=${dir} `;
}

/** 로컬 계정 env 프리픽스 — 계정 디렉터리를 절대경로로 지정한다. */
function localAccountPrefix(
	provider: Provider,
	account?: AccountProfile,
): string {
  const providerSpec = spec(provider);
  const env = providerSpec.configEnv;
	// `env` keeps the launch executable after this prefix, so the managed Host's
	// login shell can safely `exec` the complete command without treating an
	// assignment word as the executable name.
	if (!account || !env) return "";
	const profileRoot = shellQuote(account.dir);
	const sharedState = providerSpec.accountSharedStateEnv
		? ` ${providerSpec.accountSharedStateEnv}`
		: "";
	return `env ${env}=${profileRoot}${sharedState} `;
}

// 참고: 계정 미지원 프로바이더에 명시적 계정을 지정하는 시도는 agentAccount가
// fail-closed로 거부한다. 명령 조립부는 configEnv 부재 시 계정을 조용히
// 무시한다(레거시 계약) — env 없는 프로바이더에 디렉터리를 강제하지 않는다.

/** 에이전트 설정에서 '권한 확인 건너뛰기'가 켜져 있으면 위험 플래그를 붙인다.
 *  플래그는 실행 파일 바로 뒤에 넣는다 — codex처럼 서브커맨드를 쓰는 CLI는
 *  맨 뒤에 붙이면 서브커맨드의 인자로 먹힌다. Otherwise the provider's
 *  Default arguments go there: the reviewed adapter's shell words that make a
 *  provider whose own default approves on its own ask first. */
function applyPermissionFlag(
	provider: Provider,
	base: string,
	enabled: boolean,
): string {
  const flag = enabled
    ? spec(provider).skipPermFlag
    : (defaultLaunchArguments as Partial<Record<Provider, string>>)[provider];
  if (!flag) return base;
  const [bin, ...rest] = base.split(" ");
  return [bin, flag, ...rest].join(" ");
}

function applyManagedLaunchPolicy(provider: Provider, base: string): string {
	if (provider !== "codex") return base;
	// Managed processes must never stop at Codex's interactive self-update
	// prompt. Dure promotes provider versions separately from a user turn.
	return base.replace(
		/^codex(?=\s|$)/,
		"codex -c check_for_update_on_startup=false",
	);
}

function applyFlag(
	provider: Provider,
	base: string,
	override?: boolean,
): string {
	return applyPermissionFlag(
		provider,
		applyManagedLaunchPolicy(provider, base),
		override ?? Boolean(useStore.getState().skipPermissions[provider]),
	);
}

/** Build a fresh managed-provider command from a persisted permission posture,
 * without rereading mutable frontend state after the recovery fence. */
export function providerFreshManagedCmd(
	provider: Provider,
	permissionMode: "default" | "bypass_approvals",
): string {
	requireActiveProvider(provider);
	return applyPermissionFlag(
		provider,
		applyManagedLaunchPolicy(provider, spec(provider).cmd),
		permissionMode === "bypass_approvals",
	);
}

/** 원격(SSH) 실행 명령 — 플래그 반영 + account를 주면 원격 계정 디렉터리에서 실행한다.
 *  account를 안 주면 원격 호스트에 로그인된 CLI를 그대로 쓴다. */
export function providerRunCmd(
  provider: Provider,
	opts: {
		resume?: boolean;
		convId?: string;
		fork?: boolean;
		forkConversationId?: string;
		account?: AccountProfile;
		/** 에이전트별 권한 플래그 고정값 — 없으면 전역 설정 */
		skipPermissions?: boolean;
	} = {},
): string {
	requireActiveProvider(provider);
  const p = spec(provider);
  if (opts.fork && !p.conversationFork) {
    throw new Error(`${p.label} has no reviewed conversation fork adapter`);
  }
  if (opts.fork && p.conversationFork === "native_fork" && !p.forkId) {
    throw new Error(`${p.label} native fork command is unavailable`);
  }
  if (
    opts.fork &&
    p.conversationFork === "native_fork_generated" &&
    !p.forkSource
  ) {
    throw new Error(`${p.label} generated fork command is unavailable`);
  }
  if (opts.fork && p.conversationFork === "copy_and_flag" && !p.forkFlag) {
    throw new Error(`${p.label} copy fork flag is unavailable`);
  }
  if (opts.fork && !opts.convId) {
    throw new Error("fork_source_conversation_identity_required");
  }
  let base: string;
  if (opts.convId !== undefined) {
    if (!opts.convId.trim()) {
      throw new Error("conversation_identity_required");
    }
    if (!p.resumeId) {
      throw new ProviderExplicitResumeUnsupportedError(provider);
    }
    if (p.resumeIdPattern && !p.resumeIdPattern.test(opts.convId)) {
      throw new Error("conversation_resume_identity_invalid");
    }
    if (
      opts.fork &&
      p.conversationFork === "native_fork_generated" &&
      p.forkSource
    ) {
      base = p.forkSource(opts.convId);
    } else if (opts.fork && p.forkId) {
      if (!opts.forkConversationId?.trim()) {
        throw new Error("fork_conversation_identity_required");
      }
      base = p.forkId(opts.convId, opts.forkConversationId);
    } else {
      base = p.resumeId(opts.convId);
    }
    // Provider-generated fork와 copy-and-flag fork는 child identity를 launch
    // command에서 추측하지 않는다. Host의 provider event가 새 ID를 투영한다.
    if (opts.fork && p.forkFlag) base += ` ${p.forkFlag}`;
  } else {
    // Fresh/latest selection applies only when no exact identity was requested.
    base = opts.resume ? (p.resumeCmd ?? p.cmd) : p.cmd;
  }
  // 플래그를 먼저 붙인다 — 실행 파일 이름 기준으로 삽입하므로 env 프리픽스가 앞서면 안 된다.
	return (
		remoteAccountPrefix(provider, opts.account) +
		applyFlag(provider, base, opts.skipPermissions)
	);
}

/** Whether the reviewed provider adapter can resume one exact conversation.
 * Recovery must never substitute a provider's "continue latest" command. */
export function providerSupportsExplicitResume(provider: Provider): boolean {
	return isActiveProvider(provider) && typeof spec(provider).resumeId === "function";
}

/** Whether the reviewed adapter can enumerate exact provider-native
 * conversations for the current workspace. */
export function providerSupportsConversationListing(
	provider: Provider,
): boolean {
	return isActiveProvider(provider) && spec(provider).conversationList !== undefined;
}

/** Exact resume is not necessarily a safe cross-worktree fork. Only providers
 * with a reviewed copy/branch strategy may inherit a conversation on fork. */
export function providerConversationForkStrategy(
	provider: Provider,
): ProviderSpec["conversationFork"] {
	return isActiveProvider(provider) ? spec(provider).conversationFork : undefined;
}

export class ProviderExplicitResumeUnsupportedError extends Error {
	readonly code = "explicit_resume_unsupported";

	constructor(readonly provider: Provider) {
		super(providerShutdownMessage(provider) ?? `${spec(provider).label} has no reviewed explicit-conversation resume adapter`);
		this.name = "ProviderExplicitResumeUnsupportedError";
	}
}

// A standalone pane uses the login shell's PATH, which can lack dure or
// select an older installation. Probe before login: never retry a canceled
// or failed sign-in against the original home.
function localDureLogin(provider: Provider, login: string, account?: AccountProfile, first = false): string {
	const fallback = loginBase(provider);
	const args = login.slice("dure ".length);
	const warning = "Update Dure to protect the previous login on cancel.";
	if (detectDesktopPlatform() === "windows") {
		// ConPTY backslash-escapes inner quotes before cmd /C. Encode the
		// whole script so PowerShell executes it instead of printing it.
		const encoded = account && btoa(String.fromCharCode(...new TextEncoder().encode(account.dir)));
		const setup = account
			? `$env:${spec(provider).configEnv} = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('${encoded}')); $env:CODEX_SQLITE_HOME = Join-Path $HOME '.codex'; `
			: "";
		// Resolve applications explicitly so npm's .ps1 shims cannot block
		// the .cmd launchers on machines with restricted script execution.
		const [program, ...options] = fallback.split(" ");
		const script = setup + (first ? "$env:DURE_CODEX_FIRST_LOGIN=1; " : "") +
			"$cli = Get-Command dure -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1; " +
			`if ($cli -and ((& $cli accounts help 2>$null) -match '${login}')) { & $cli ${args} } ` +
			`else { [Console]::Error.WriteLine('${warning}'); $LASTEXITCODE = 2; ` +
			`& (Get-Command ${program} -CommandType Application | Select-Object -First 1) ${options.join(" ")} }; exit $LASTEXITCODE`;
		return `powershell.exe -NoProfile -EncodedCommand ${utf16LeBase64(script)}`;
	}
	const script = (first ? "export DURE_CODEX_FIRST_LOGIN=1; " : "") +
		'trap "exit 2" INT TERM HUP; for cli in dure "$HOME/.local/bin/dure"; do ' +
		`if "$cli" accounts help 2>/dev/null | grep -Fq "${login}"; then exec "$cli" ${args}; fi; done; ` +
		`echo "${warning}" >&2; exec ${fallback}`;
	return `${localAccountPrefix(provider, account)}sh -c ${shellQuote(script)}`;
}

/** Whether stopping a local sign-in halfway keeps the working login intact,
 * so Settings → Accounts can offer "Sign in again" while the login still works. */
export function signInKeepsWorkingLogin(provider: Provider): boolean {
	return spec(provider).signInKeepsWorkingLogin === true;
}

/** The local login protected by Dure's Codex launcher. Null means the
 * default home. Other providers have no Codex settings to check. */
export function codexSignInHome(provider: Provider, dir?: string) {
	return spec(provider).localLoginCmd ? dir ?? null : undefined;
}

/** Provider login command for either the system credential or one profile.
 * An account of a provider whose accounts reach it only through Dure signs
 * in through the backend, which runs the provider on the account's folder. */
export function providerLoginCmd(
	provider: Provider,
	account?: AccountProfile,
	first = false,
): string {
	requireActiveProvider(provider);
	const login = spec(provider).localLoginCmd;
	if (login) return localDureLogin(provider, login, account, first);
	if (account && spec(provider).accountsThroughDure) {
		const name = providerAccountDirectoryName(account).slice(provider.length + 1);
		// The app's own backend, which holds its accounts, whatever the
		// CLI's default backend is.
		return `dure accounts add ${provider} --name ${shellQuote(name)} --backend local`;
	}
	return localAccountPrefix(provider, account) + loginBase(provider);
}

/** The command that removes an account of a provider whose accounts reach it
 * only through Dure: the backend signs it out, then deletes its folder with
 * its sign-in. Undefined for other providers, whose folders Dure keeps. */
export function providerAccountRemoveCmd(
	account: AccountProfile,
): string | undefined {
	if (!spec(account.provider).accountsThroughDure) return undefined;
	return `dure accounts remove ${account.provider} --account ${shellQuote(providerAccountDirectoryName(account))} --backend local`;
}

/** The folder name of a new account of a provider whose accounts reach it only
 * through Dure: the backend's sign-in takes lowercase letters, digits, - and
 * _ only, and the name is also its account ID there. `taken` holds the folder
 * names already in use. */
export function accountThroughDureFolderName(
	name: string,
	taken: readonly string[],
): string {
	const base =
		name
			.toLowerCase()
			.replace(/[^a-z0-9_-]+/g, "-")
			.replace(/^-+|-+$/g, "") || "account";
	let candidate = base;
	for (let next = 2; taken.includes(candidate); next += 1) {
		candidate = `${base}-${next}`;
	}
	return candidate;
}

/** 원격 호스트에서 이 계정으로 로그인하는 명령 — 자격증명은 원격에만 생긴다. */
export function remoteLoginCmd(account: AccountProfile): string {
	return (
		remoteAccountPrefix(account.provider, account) +
		remoteLoginBase(account.provider)
	);
}

/** The sign-in of the provider's default login, to run on a remote host. A
 * profile folder the host's shell sets is left out, as the backend leaves it
 * out when it starts an agent on the default login. */
export function providerDefaultRemoteLoginCmd(provider: Provider): string {
	const env = spec(provider).configEnv;
	return (env ? `env -u ${env} ` : "") + remoteLoginBase(provider);
}

function remoteLoginBase(provider: Provider): string {
	requireActiveProvider(provider);
	const { localLoginCmd, remoteLoginCmd } = spec(provider);
	if (localLoginCmd && remoteLoginCmd) {
		const script = `trap "exit 2" INT TERM HUP; if dure accounts help 2>/dev/null | grep -Fq "${localLoginCmd}"; ` +
			`then exec ${localLoginCmd} --device-auth; else exec ${remoteLoginCmd}; fi`;
		return `sh -c ${shellQuote(script)}`;
	}
	return remoteLoginCmd ?? loginBase(provider);
}

function loginBase(provider: Provider): string {
  const p = spec(provider);
  return p.loginCmd ?? p.cmd;
}
