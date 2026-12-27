// DesktopBar's designated store-wiring point (cluster wiring hook). Every
// global-store subscription the desktop tab strip needs lives here; the
// component consumes the returned values and keeps rendering only. Each
// selector stays its own useStore subscription so rerender semantics match
// the previous inline wiring exactly.
import { useChannelsTabShown } from "@/components/team/TeamSpaceRoot";
import { useShortcutKeys } from "@/lib/settings/catalogShortcuts";
import { DEFAULT_UI_PREFS } from "@/lib/settings/uiPrefs";
import { showsSpaceTabs, shownMainView } from "@/lib/sidebar/sidebarTabs";
import { useWindowMainView, useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useStore } from "@/store";

export function useDesktopBarState() {
  const spaces = useStore((s) => s.spaces);
  const activeSpaceId = useStore((s) => s.activeSpaceId);
  // Whether a Space is on screen, by the rule the main area follows: not
  // while Work or Channels is in front of the deck. The tabs show only then.
  const tabsShown = showsSpaceTabs(
    shownMainView(useWindowMainView(), useChannelsTabShown()),
  );
  const shownSpaceId = tabsShown ? activeSpaceId : undefined;
  // Going to a Space from Work or Channels brings the deck, and its tabs, forward.
  const showSpaces = useWindowSidebarStore((s) => s.showSpaces);
  const setActiveSpace = useStore((s) => s.setActiveSpace);
  const addSpace = useStore((s) => s.addSpace);
  const renameSpace = useStore((s) => s.renameSpace);
  const reorderSpace = useStore((s) => s.reorderSpace);
  const sshHosts = useStore((s) => s.sshHosts);
  // 설정 › 일반 › 탐색 › 탭 순서. '가장 최근'이면 마지막으로 머문 탭이 앞으로
  // 오고, 그 동안 끌어다 놓기는 다음 전환에 덮어써지므로 손잡이를 내린다.
  const tabOrder = useStore((s) => s.uiPrefs?.tabOrder ?? DEFAULT_UI_PREFS.tabOrder);
  const spaceVisits = useStore((s) => s.spaceVisits);
  const newSpaceKeys = useShortcutKeys("new-desktop");
  return {
    spaces,
    activeSpaceId,
    tabsShown,
    shownSpaceId,
    showSpaces,
    setActiveSpace,
    addSpace,
    renameSpace,
    reorderSpace,
    sshHosts,
    tabOrder,
    spaceVisits,
    newSpaceKeys,
  };
}

/** Text-size wiring for the bar's workspace and terminal font control. */
export function useFontSizeControlState() {
  const size = useStore((s) => s.terminalFontSize);
  const setSize = useStore((s) => s.setTerminalFontSize);
  const decreaseKeys = useShortcutKeys("font-dec");
  const resetKeys = useShortcutKeys("font-reset");
  const increaseKeys = useShortcutKeys("font-inc");
  return { size, setSize, decreaseKeys, resetKeys, increaseKeys };
}


/** Deferred read for the ⌘1..9 handler — the same tab-order inputs the
 *  visible strip subscribes to, sampled at keypress time. */
export function readDesktopTabOrderState() {
  const state = useStore.getState();
  return {
    spaces: state.spaces,
    tabOrder: state.uiPrefs?.tabOrder ?? DEFAULT_UI_PREFS.tabOrder,
    spaceVisits: state.spaceVisits,
  };
}
