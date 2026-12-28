import { expect, it } from "vitest";

import { normalizePersistedState, persistedSlice } from "@/lib/persistence/persistedAppState";
import { MAX_SPLITTER_SIZE } from "@/lib/settings/paneLayout";

it.each([undefined, 1, 3, MAX_SPLITTER_SIZE])(
  "restores the pane gap without a settings field (saved %s)",
  (saved) => {
    const state = normalizePersistedState(saved === undefined ? {} : { uiPrefs: { splitterSize: saved } });
    expect(state.uiPrefs.splitterSize).toBe(saved ?? 4);
    expect(persistedSlice(state).uiPrefs.splitterSize).toBe(saved ?? 4);
  },
);
