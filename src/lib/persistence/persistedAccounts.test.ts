import { describe, expect, it } from "vitest";
import {
  normalizePersistedAccountsToForget,
  normalizePersistedActiveAccounts,
} from "@/lib/persistence/persistedAccounts";
import {
  normalizePersistedState,
  persistedSlice,
} from "@/lib/persistence/persistedAppState";
import { convergePersistedAppState } from "@/lib/persistence/persistedAppStateConvergence";
import type { AccountProfile } from "@/types";

const accounts: AccountProfile[] = [
  {
    id: "acc-crispy",
    provider: "codex",
    name: "crispy",
    dir: "/Users/test/.hebbian/accounts/codex-crispy",
  },
  {
    id: "acc-claude",
    provider: "claude",
    name: "Claude work",
    dir: "/Users/test/.hebbian/accounts/claude-work",
  },
];

describe("persisted provider accounts", () => {
  it("preserves valid Codex and Claude selectors across app restart", () => {
    expect(
      normalizePersistedActiveAccounts(
        {
          codex: "acc-crispy",
          claude: "acc-claude",
        },
        accounts,
      ),
    ).toEqual({
      codex: "acc-crispy",
      claude: "acc-claude",
    });
  });

  it("drops stale, mismatched, and unsupported selectors", () => {
    expect(
      normalizePersistedActiveAccounts(
        {
          codex: "acc-claude",
          claude: "missing",
          gemini: "acc-gemini",
        },
        accounts,
      ),
    ).toEqual({});
  });
});

describe("removed accounts the backend is still to forget (#3202)", () => {
  const work = { id: "acc-work", provider: "codex" as const };
  const home = { id: "acc-home", provider: "claude" as const };

  it("load as one entry an ID of a known provider, and are always written", () => {
    expect(
      normalizePersistedAccountsToForget([
        work,
        { ...work },
        { id: "", provider: "codex" },
        { id: "acc-odd", provider: "unknown" },
        { id: 7, provider: "claude" },
        null,
        home,
      ]),
    ).toEqual([work, home]);
    expect(normalizePersistedAccountsToForget(undefined)).toEqual([]);
    const loaded = normalizePersistedState({ accountsToForget: [work] });
    expect(loaded.accountsToForget).toEqual([work]);
    expect(persistedSlice(loaded).accountsToForget).toEqual([work]);
    expect(persistedSlice(normalizePersistedState({})).accountsToForget).toEqual([]);
  });

  it("keep what another window queued while this one settled its own", () => {
    const base = normalizePersistedState({ accountsToForget: [work] });
    const settled = { ...base, accountsToForget: [] };
    const queued = { ...base, accountsToForget: [work, home] };
    expect(convergePersistedAppState(base, settled, queued).accountsToForget).toEqual([home]);
    expect(convergePersistedAppState(base, queued, settled).accountsToForget).toEqual([home]);
  });
});
