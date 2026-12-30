import { useMemo } from "react";
import { runShell } from "@/lib/ipc/process";
import { providerExecutable } from "@/lib/agents/providerPreflight";
import { ACTIVE_PROVIDER_IDS } from "@/lib/agents/providers";
import { agentSshHostId } from "@/lib/agents/agentHostReferences";
import { canLaunchProvider, launchPlatform, orderedProviders } from "@/lib/agents/providerCatalog";
import { homeDir, providerPreflight } from "@/lib/ipc";
import {
  type DesktopPlatform,
  detectDesktopPlatform,
} from "@/lib/workspace/desktop/desktopPlatform";
import { useStore } from "@/store";
import { PROVIDERS, type Agent, type Provider } from "@/types";

const WINDOWS_PREFLIGHT_CONCURRENCY = 4;

/** Windows owns executable discovery in the native preflight adapter. A
 * login-shell `command -v` probe can accidentally launch the WSL app alias and
 * report an empty result even when a native CLI is already on PATH. */
async function detectWindowsInstalledProviders(): Promise<Provider[]> {
  const cwd = await homeDir();
  const queue = [...ACTIVE_PROVIDER_IDS];
  const installed = new Set<Provider>();
  const failures: unknown[] = [];

  const probeNext = async (): Promise<void> => {
    const provider = queue.shift();
    if (!provider) return;
    try {
      const result = await providerPreflight({
        provider,
        command: providerExecutable(provider),
        cwd,
      });
      const spec = PROVIDERS[provider];
      if (
        result.executable &&
        (!spec.installationProbeRequiresReady || result.ready)
      ) {
        installed.add(provider);
      }
    } catch (error) {
      failures.push(error);
    }
    await probeNext();
  };

  await Promise.all(
    Array.from(
      { length: Math.min(WINDOWS_PREFLIGHT_CONCURRENCY, queue.length) },
      probeNext,
    ),
  );
  if (failures.length > 0) throw failures[0];
  return ACTIVE_PROVIDER_IDS.filter((provider) => installed.has(provider));
}

/** PATH에 실제로 있는 에이전트 CLI를 한 번에 훑는다(로그인 셸 PATH 기준).
 *  `continue`처럼 셸 키워드와 이름이 겹치는 경우가 있어 절대경로만 설치로 친다.
 *  A login shell that failed without printing the lookup rejects: it says
 *  nothing about what is installed, so it must not read as "none". */
export async function detectInstalledProviders(
  platform: DesktopPlatform = detectDesktopPlatform(),
): Promise<Provider[]> {
  if (platform === "windows") return detectWindowsInstalledProviders();
  const binaries = ACTIVE_PROVIDER_IDS.map((id) => [id, PROVIDERS[id].cmd.split(" ")[0]] as const);
  const script = binaries
    .map(([id, bin]) => `printf '%s\\t%s\\n' ${id} "$(command -v -- ${bin} 2>/dev/null)"`)
    .join("; ");
  const out = await runShell(script);
  if (out.code !== 0 && out.stdout.trim() === "") {
    throw new Error(`provider detection shell failed (${out.code}): ${out.stderr.trim()}`);
  }
  const found = new Set(
    out.stdout
      .split("\n")
      .map((line) => line.split("\t"))
      .filter(([, path]) => path?.startsWith("/"))
      .map(([id]) => id),
  );
  return ACTIVE_PROVIDER_IDS.filter((id) => found.has(id));
}

let refreshesStarted = 0;
let publishedRefresh = 0;

/** Detect again and publish the result app-wide — menus, Add Agent and
 *  Settings all read it. The latest-started refresh that succeeds wins: a slow
 *  one started before an install cannot overwrite what the install added, and
 *  a failed one keeps the last published list. */
export async function refreshInstalledProviders(): Promise<boolean> {
  const refresh = ++refreshesStarted;
  const providers = await detectInstalledProviders().catch(() => undefined);
  if (providers && refresh > publishedRefresh) {
    publishedRefresh = refresh;
    useStore.getState().setInstalledAgents(providers);
  }
  return providers !== undefined;
}

/** Includes missing programs for setup, remote starts and the phone offer. */
export function useVisibleProviders(): Provider[] {
  const installed = useStore((state) => state.installedAgents);
  return useMemo(() => orderedProviders(installed), [installed]);
}

export function availableProviders(
  installed: readonly Provider[] = useStore.getState().installedAgents,
  platform: DesktopPlatform = detectDesktopPlatform(),
): Provider[] {
  return orderedProviders(installed).filter((id) =>
    (PROVIDERS[id].featured || installed.includes(id)) && canLaunchProvider(id, platform),
  );
}

export function useAvailableProviders(source?: Agent | string): Provider[] {
  const hostId = useStore((state) =>
    typeof source === "string" ? source : source && agentSshHostId(source, state.projects),
  );
  const platform = launchPlatform(Boolean(hostId));
  const installed = useStore((state) => state.installedAgents);
  return useMemo(() => availableProviders(installed, platform), [installed, platform]);
}

/** 설치되어 있고 bundled delegation adapter까지 있는 provider만 남긴다. */
export function useWorkflowDelegateProviders(current?: Provider): Provider[] {
	const installed = useStore((state) => state.installedAgents);
	const visible = useVisibleProviders();
	return useMemo(
		() =>
			visible.filter(
				(provider) =>
					PROVIDERS[provider].workflowDelegate === true &&
					(provider === current || (installed.includes(provider) && canLaunchProvider(provider, detectDesktopPlatform()))),
			),
		[current, installed, visible],
	);
}
