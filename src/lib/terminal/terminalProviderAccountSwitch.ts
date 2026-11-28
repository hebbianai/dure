// Account switching for a Spaces row.

import type { Provider } from "@/types";

/** 계정 전환이 알아야 하는 행의 최소 정보. */
interface ProviderRowTarget {
  readonly key: string;
  readonly agentId?: string;
  readonly provider?: Provider | null;
}

export interface ProviderRowAccountDeps {
  readonly switchAgentCredential: (
    agentId: string,
    accountId: string | null,
    sourcePanelId: string,
  ) => Promise<void>;
  readonly setActiveAccount: (provider: Provider, accountId?: string) => void;
}

/**
 * 계정 전환 — 에이전트는 backend-owned runtime transition을 실행하고,
 * 일반 터미널만 그 프로바이더의 다음-launch 활성 계정을 바꾼다.
 */
export async function switchProviderRowAccount(
  row: ProviderRowTarget,
  accountId: string | null,
  deps: ProviderRowAccountDeps,
): Promise<boolean> {
  if (row.agentId) {
    await deps.switchAgentCredential(
      row.agentId,
      accountId,
      row.key,
    );
    return true;
  }
  if (!row.provider) return false;
  deps.setActiveAccount(row.provider, accountId ?? undefined);
  return true;
}
