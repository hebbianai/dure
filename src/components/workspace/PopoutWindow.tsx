// ?popout=<desktopId>로 열린 pane 분리 경량 창 — diff/소스 제어 창과 같은
// bare-root: 사이드바·데스크탑 바·상태 바 없이 그 popout 데스크탑의 pane들만
// 렌더한다(사용자 요청: "다른 desktop 여는 것처럼 무거울 필요 없다").
// Workspace를 그대로 쓰므로 pane drag&drop(재분리 포함)은 동작한다.
// Closing the window returns its panes to the Space they came from.
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect } from "react";
import { Undo2 } from "lucide-react";
import { useStore } from "@/store";
import { PanelStatus } from "@/components/common/PanelStatus";
import { Titled } from "@/components/ui/tooltip";
import { Workspace } from "@/components/workspace/Workspace";
import {
  SecondaryWindowShell,
  useSecondaryWindowBoot,
  windowChromeDragHandler,
} from "@/components/workspace/SecondaryWindowShell";
import { installPaneShortcuts } from "@/lib/workspace/pane/paneShortcuts";
import {
  popoutWindowStays,
  returnPopoutPanels,
} from "@/lib/workspace/window/popout";
import {
  useClosePaneShortcut,
  useTerminalFontShortcut,
} from "@/lib/workspace/window/windowShortcutHooks";
import { preloadTerminalFont } from "@/lib/terminal/renderer/terminalFontPreload";
import { installDesktopVisibilityLeasePublisher } from "@/lib/workspace/desktop/desktopVisibilityLeaseRuntime";
import { t } from "@/lib/i18n";
import { PopoutResizeHandles } from "@/components/workspace/PopoutResizeHandles";
import { useDurableWindowClose } from "@/lib/workspace/window/useDurableWindowClose";
import { startSavingWindowFrame } from "@/lib/workspace/window/windowSavedFrameRuntime";
import {
  secondaryTitleInset,
  shellChromeClass,
  useWindowShellShape,
  windowHasNativeCaption,
} from "@/lib/workspace/window/windowShellShape";
import { cn } from "@/lib/utils";

/** Request the popout window to close through its single durable close path. */
function requestPopoutWindowClose() {
  void getCurrentWindow()
    .close()
    .catch((error) => console.error("[popout] close not asked", error));
}

export function PopoutWindowRoot({ desktopId }: { desktopId: string }) {
  const fullscreen = useWindowShellShape();
  const nativeCaption = windowHasNativeCaption();
  const desktop = useStore((s) => s.spaces.find((d) => d.id === desktopId));
  // Shared secondary-window boot (dark class, language, keyboard focus,
  // store sync, native title following the desktop name).
  const lang = useSecondaryWindowBoot(desktop?.name ?? t("workspace.popout.detachedPane"));
  // Popout도 on-screen desktop 소유자다. 메인 창의 자동 Host rehost가 이
  // desktop을 off-screen으로 오인하지 않도록 동일한 lease를 게시한다.
  useEffect(
    () => installDesktopVisibilityLeasePublisher(desktopId),
    [desktopId],
  );
  // 커스텀 터미널 글꼴 선로드 — 없으면 첫 xterm 셀 측정이 폴백 메트릭으로
  // 이뤄져 fit이 창 크기와 어긋난다(x6r과 같은 부류, App과 동일 처치).
  useEffect(() => {
    preloadTerminalFont(useStore.getState().uiPrefs?.terminalFontFamily ?? "");
  }, []);
  // activeSpaceId는 창별 비영속 상태다. 이 창에서 전역 기본값을 읽는 명령과
  // 메뉴가 popout 데스크탑을 대상으로 삼게 맞춘다. TerminalView 표시 권한은
  // Workspace의 explicit active prop이 별도로 소유한다.
  useEffect(() => {
    const state = useStore.getState();
    if (state.activeSpaceId !== desktopId) state.setActiveSpace(desktopId, "reveal");
  }, [desktopId]);
  // The window comes back where the person left it, at the size they gave it.
  useEffect(() => startSavingWindowFrame(), []);
  // 이 창에도 pane 단축키를 단다 — 창마다 keydown 리스너가 별개라 App에만
  // 설치하면 분리 창에서는 ⌘W·⌘D·⌥⌘화살표·폰트 조절이 전부 죽는다.
  // 대상 데스크탑을 명시해 다른 창의 pane을 조작하는 사고를 막는다.
  useTerminalFontShortcut();
  useClosePaneShortcut(desktopId);
  useEffect(() => installPaneShortcuts(desktopId), [desktopId]);

  // The window closes one way, asked by "Return" or by its own close button:
  // its panes go back, this WebView's durable projection converges, then it
  // closes. It stays open while it still shows a pane that could not go back.
  useDurableWindowClose({
    prepare: async () => {
      await returnPopoutPanels(desktopId);
    },
    stays: () => popoutWindowStays(desktopId),
    onFailure: (error) =>
      console.error("[popout] durable close transaction failed", error),
  });

  // On macOS, the frameless overlay window needs this top drag strip for the
  // traffic lights, title, and Return button (kept even if the desktop goes
  // away so the window can still be moved and closed). On Windows and Linux
  // the OS caption already shows the title and window controls, so the strip
  // is omitted and Return lives in the pane header actions instead.
  const header = nativeCaption ? null : (
    <header
      data-tauri-drag-region
      className="flex h-9 shrink-0 items-center gap-2 pr-2"
      style={{ paddingLeft: secondaryTitleInset() }}
      onMouseDown={windowChromeDragHandler()}
    >
      <span className="pointer-events-none min-w-0 flex-1 truncate text-xs font-medium">
        {desktop?.name ?? t("workspace.popout.detachedPane")}
      </span>
      <Titled title={t("workspace.popout.returnHint")}>
        <button
          type="button"
          className="flex h-6 items-center gap-1 rounded px-2 text-[11px] text-muted-foreground hover:bg-accent hover:text-foreground"
          onClick={requestPopoutWindowClose}
        >
          <Undo2 className="size-3.5" />
          {t("workspace.popout.returnAction")}
        </button>
      </Titled>
    </header>
  );

  return (
    <SecondaryWindowShell
      key={lang}
      // The window is one pane card: the pane surface it already wore, now
      // with the shell's 12px corners and shadow like the other secondary
      // windows — it showed square corners over the rounded native material
      // (owner report 2026-09-10).
      className={cn(
        "popout-window overflow-hidden bg-glass-pane",
        shellChromeClass(fullscreen),
      )}
    >
      {/* Native-caption frames already have OS resize borders; keeping the
          in-content handles without a top strip would cover the pane header. */}
      {!nativeCaption && <PopoutResizeHandles />}
      {header}
      {/* Workspace is positioned absolute inset-0, so this relative anchor keeps
          it below the top strip on macOS. Marking native-caption popouts lets
          CSS square the outer workspace card without overriding the shared
          --glass-radius-pane token inherited by floating notices and panes. */}
      <div
        className="relative min-h-0 flex-1"
        data-native-caption={nativeCaption ? "" : undefined}
      >
        {desktop ? (
          <Workspace
            desktopId={desktopId}
            active
            onReturnPopout={nativeCaption ? requestPopoutWindowClose : undefined}
          />
        ) : (
          <PanelStatus size="xs">{t("workspace.popout.noDetachedDesktop")}</PanelStatus>
        )}
      </div>
    </SecondaryWindowShell>
  );
}
