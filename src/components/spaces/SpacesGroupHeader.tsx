// 스페이스 목록의 데스크탑 그룹 머리행 — SpacesPane에서 추출한 렌더 전용 조각.
// 드롭 타깃 여부와 액션은 부모가 소유하고 prop으로 내려온다; 활성 여부만 이
// 머리행이 스토어에서 직접 읽는다(스페이스 전환이 바뀐 두 머리행만 다시
// 그리도록). 드래그·드롭 자체는 감싼 SpacesDesktopSection 하나가 받는다 —
// 머리행이 따로 받으면 pane 탭 드롭이 두 번 이동했다.
//
// Figma 2386:41113/41114: pt-6px·px-8px 컨테이너 안에 Sidebar/Label
// (px-8px py-4px rounded-6px, 13px medium foreground 70%, 18px 줄높이).
// 6 + 4 + 18 + 4 = 32px — 머리행 높이는 패딩에서 나오고 고정 높이를 두지 않는다.
//
import { ActivityDot } from "@/components/agents/StatusBits";
import { confirmAndCloseDesktop } from "@/lib/workspace/desktop/desktopClose";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { t } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { sidebarSectionLabelTone } from "@/components/sidebar/SidebarItems";
import { DesktopAddMenuButton, type SpaceAgentStart } from "@/components/spaces/DesktopAddMenuButton";
import { useIsActiveDesktop } from "@/components/spaces/useSpacesPaneState";
import { DisclosureChevron } from "@/components/ui/disclosure-chevron";
import { openContextMenuFromKey } from "@/lib/ui/keyboardContextMenu";
import { OverflowRevealText } from "@/components/ui/overflow-reveal-text";
import { Titled } from "@/components/ui/tooltip";

export interface SpacesGroupHeaderProps extends SpaceAgentStart {
  desktop: { readonly id: string; readonly name: string };
  /** 행 드래그가 이 섹션 위에 있을 때 한 단 진한 하이라이트 */
  isDropTarget: boolean;
  onActivate: (desktopId: string) => void;
  onAddTerminal: (desktopId: string) => void;
  /** 마지막 일반 데스크탑은 닫을 수 없다 — 호출자가 판정 */
  canClose: boolean;
  /** 이 데스크탑에서 주의가 필요한 세션 수(error·blocked·input). 0이면
   *  아무것도 그리지 않는다 — 잘 돌아가는 중은 조용한 것이 기본값(SOUL §5.1).
   *  스크롤 밖·접힌 그룹의 대기 세션을 머리행이 대신 말해 준다. */
  attentionCount?: number;
  /** Terminal programs here that report they are waiting, on rows Host
   *  attention has not already counted. */
  programStatusCount?: number;
  /** Whether this space's section is folded away. */
  collapsed?: boolean;
  /** Fold the section. Omitted leaves the heading unfoldable and chevronless —
   *  a chevron on a row that cannot fold promises an action that is not
   *  there. */
  onToggleCollapsed?: () => void;
}

/** Attention rollup glyph for the Space heading: a 5px
 *  blocked-status dot and a mono count, drawn only when someone is waiting on
 *  a human. Zero draws nothing — silence is the default (SOUL §5.1). */
function SpacesAttentionRollup({
  count,
  programStatusCount = 0,
}: {
  count: number;
  programStatusCount?: number;
}) {
  return (
    <>
      {count > 0 && (
        <span
          className="ml-1.5 flex shrink-0 items-center gap-1 font-mono text-meta text-muted-foreground"
          aria-label={t("spaces.group.attentionCount", { n: count })}
        >
          <ActivityDot
            activity="blocked"
            still
            decorative
            className="block size-[5px]"
          />
          {count}
        </span>
      )}
      <SpacesProgramStatusRollup count={programStatusCount} />
    </>
  );
}

/** Terminal programs that say they are waiting, kept apart from Host attention
 *  beside it: the hollow dot marks a program's claim rather than a Host fact,
 *  and the label says whose words these are (#408). */
function SpacesProgramStatusRollup({ count }: { count: number }) {
  if (count <= 0) return null;
  const label = t("spaces.group.programStatusCount", { n: count });
  return (
    <Titled title={label}>
      <span
        className="ml-1.5 flex shrink-0 items-center gap-1 font-mono text-meta text-muted-foreground"
        aria-label={label}
        data-space-program-status-rollup=""
      >
        <span className="block size-[5px] rounded-full border border-status-warn" />
        {count}
      </span>
    </Titled>
  );
}

export function SpacesGroupHeader({
  desktop,
  isDropTarget,
  onActivate,
  sshFolder,
  onAddAgent,
  onAddTerminal,
  canClose,
  attentionCount = 0,
  programStatusCount = 0,
  collapsed = false,
  onToggleCollapsed,
}: SpacesGroupHeaderProps) {
  // 활성 데스크탑 — 라벨 색은 바뀌지 않는다(시안에 활성 상태가 없다).
  // aria-current로만 나가고, 지금 어느 데스크탑인지는 창 상단 탭이 말한다.
  const isActive = useIsActiveDesktop(desktop.id);
  return (
    <ContextMenu>
      <ContextMenuTrigger asChild>
        <div
          className={cn(
            "group/desktop group/label flex h-5 items-center gap-1 rounded-md",
            "px-2",
            isDropTarget && "bg-accent/60 ring-1 ring-ring/40",
          )}
        >
          <h3 className="flex min-w-0 flex-1">
            <Titled title={desktop.name}>
              <button
                onKeyDown={openContextMenuFromKey}
                type="button"
                aria-current={isActive ? "page" : undefined}
                data-desktop-id={desktop.id}
                className="flex min-w-0 flex-1 items-center rounded-sm px-2 text-left focus-visible:inset-ring-1 focus-visible:inset-ring-ring focus-visible:outline-none"
                aria-expanded={onToggleCollapsed ? !collapsed : undefined}
                onClick={onToggleCollapsed ?? (() => onActivate(desktop.id))}
              >
                <span
                  className={cn(
                    "min-w-0 text-meta leading-[18px] font-medium",
                    sidebarSectionLabelTone(),
                  )}
                >
                  <OverflowRevealText text={desktop.name} />
                </span>
                <SpacesAttentionRollup
                  count={attentionCount}
                  programStatusCount={programStatusCount}
                />
                {onToggleCollapsed && (
                  <span className="flex shrink-0 items-center gap-2 pl-2">
                    <DisclosureChevron hint open={!collapsed} />
                  </span>
                )}
              </button>
            </Titled>
          </h3>
          <DesktopAddMenuButton
            desktop={desktop}
            sshFolder={sshFolder}
            onAddAgent={onAddAgent}
            onAddTerminal={onAddTerminal}
          />
        </div>
      </ContextMenuTrigger>
      <ContextMenuContent className="w-44">
        <ContextMenuItem onClick={() => onActivate(desktop.id)}>
          {t("spaces.desktop.moveTo", { name: desktop.name })}
        </ContextMenuItem>
        <ContextMenuSeparator />
        <ContextMenuItem
          variant="destructive"
          disabled={!canClose}
          onClick={() => void confirmAndCloseDesktop(desktop.id, desktop.name)}
        >
          {t("common.closeDesktop")}
        </ContextMenuItem>
      </ContextMenuContent>
    </ContextMenu>
  );
}
