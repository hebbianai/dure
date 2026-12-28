// Row subscriptions stay separate from those of the lazy pane menu.
import { pinKeyOfPane } from "@/lib/agents/agentPin";
import { isPanePinned } from "@/lib/workspace/pane/panePin";
import { useStore } from "@/store";

/** Store wiring for useSpaceMenuAccounts — the account-menu derivation itself
 *  stays beside the rows. */
export function useSpaceMenuAccountsState() {
  const accounts = useStore((s) => s.accounts);
  const activeAccounts = useStore((s) => s.activeAccounts);
  return { accounts, activeAccounts };
}

export function useOpenSpaceRowState(space: { desktopId: string; panelId?: string; key: string; focused?: boolean }) {
  const isFocused = useStore(
    (state) =>
      state.activeSpaceId === space.desktopId &&
      (space.focused ?? (state.focusCtx?.key === (space.panelId ?? space.key))),
  );
  return { isFocused };
}

/** Pane pin and move targets — subscribed only while a row menu is open
 *  (OpenSpaceRowMenu mounts inside the Radix content). */
export function useOpenSpaceMenuState(space: { desktopId: string; panelId?: string; key: string; agentId?: string }) {
  const desktops = useStore((state) => state.desktops);
  // The pin of a pane that shows an agent is the agent's (agentPin).
  const agent = useStore((state) =>
    space.agentId === undefined ? undefined : state.agents.find((each) => each.id === space.agentId),
  );
  const pinKey = pinKeyOfPane(space.desktopId, space.panelId ?? space.key, agent);
  const pinned = useStore((state) => isPanePinned(state.pinnedPanes, pinKey));
  const togglePanePin = useStore((state) => state.togglePanePin);
  return { desktops, pinned, togglePin: () => togglePanePin(pinKey) };
}
