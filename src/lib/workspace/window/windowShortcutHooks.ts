// 창 단위 키보드 단축키 훅 — App 루트뿐 아니라 popout 등 bare 창 루트도 같은
// 훅을 마운트한다. 창(웹뷰)마다 keydown 리스너가 별개라, App에만 설치하면
// 분리된 창에서는 설정에 "활성"이라 표시된 단축키가 전부 죽는다
// (2026-08-01 UX 검수). 로직은 App.tsx에서 그대로 옮겨 왔다.

import { getDockview } from "@/lib/workspace/dock/dockRegistry";
import { closePaneWithPinGuard } from "@/lib/workspace/pane/paneClose";
import { closePanelById } from "@/lib/workspace/pane/paneCloseCoordinator";
import { paneCommandSpaceId } from "@/lib/workspace/pane/paneCommandSpace";
import { panePinKey } from "@/lib/workspace/pane/panePin";
import { useCatalogShortcuts } from "@/lib/settings/catalogShortcuts";
import { DEFAULT_TERMINAL_FONT_SIZE } from "@/lib/terminal/renderer/terminalFont";
import { useStore } from "@/store";

function setTerminalFontSize(size: number | ((current: number) => number)): void {
  useStore.getState().setTerminalFontSize(size);
}

/** Cmd/Ctrl +/−/0 resize the font of every local and SSH terminal. The
 *  chords act on the terminal itself, so a focused terminal never keeps them,
 *  whatever Terminal first says. */
export function useTerminalFontShortcut() {
  useCatalogShortcuts("capture", [
    { id: "font-inc", yieldTo: [], run: () => setTerminalFontSize((n) => n + 1) },
    { id: "font-dec", yieldTo: [], run: () => setTerminalFontSize((n) => n - 1) },
    { id: "font-reset", yieldTo: [], run: () => setTerminalFontSize(DEFAULT_TERMINAL_FONT_SIZE) },
  ]);
}

/** Close a Space's active pane through the pin and session-end confirmations
 *  the pane's X button uses. False when there is no active pane. */
export function closeActivePane(targetDesktopId?: string): boolean {
  const desktopId = paneCommandSpaceId(targetDesktopId);
  if (desktopId === undefined) return false;
  const active = getDockview(desktopId)?.activePanel;
  if (!active) return false;
  void closePaneWithPinGuard({
    id: active.api.id,
    pinKey: panePinKey(desktopId, active.api.id),
    title: active.api.title,
    params: active.params,
    close: () => closePanelById(active.api.id, desktopId),
  });
  return true;
}

/** Ctrl/Cmd+W → 활성 pane(패널) 닫기. 명시적 Hmux departure receipt를 먼저
 *  받은 뒤 Dockview를 제거하고, Workspace는 view detach/legacy cleanup만 한다.
 *
 *  targetDesktopId: popout 창처럼 이 창이 항상 한 데스크탑만 그릴 때 넘긴다 —
 *  activeSpaceId는 메인 창 기준이라, 그대로 쓰면 이 창의 ⌘W가 다른 창의
 *  pane을 persisted 경로로 닫아버릴 수 있다. */
export function useClosePaneShortcut(targetDesktopId?: string) {
  // Capture phase, ahead of a terminal that would otherwise take the key.
  // With Terminal first, a focused terminal keeps Ctrl+W for its shell; Cmd+W,
  // which a terminal never sends, still closes the pane.
  useCatalogShortcuts("capture", [
    { id: "close-pane", yieldTo: ["terminal-first"], run: () => closeActivePane(targetDesktopId) },
  ]);
}
