/**
 * 렌더 기준의 활성 데스크탑. 저장된 activeSpaceId가 목록에 없으면(다른
 * 창에서의 삭제, 미영속 상태의 rehydrate 등) 첫 데스크탑으로 폴백한다.
 * App의 WorkspaceDeck 렌더와 pane 단 reveal 게이트가 반드시 같은 값을 봐야
 * "화면엔 보이는데 게이트는 비활성"인 어긋남이 생기지 않는다.
 */
export function visibleActiveDesktopId(
  spaces: readonly { id: string }[],
  activeSpaceId: string | undefined,
): string | undefined {
  return spaces.some((desktop) => desktop.id === activeSpaceId)
    ? activeSpaceId
    : spaces[0]?.id;
}

/**
 * The Spaces a full window's deck may keep mounted. A popout Space lives in
 * its own window (`spaceWindowAccepts`), so the deck holds one only while it
 * is the Space this window shows, as a window of the older `?desktop` form
 * opened on a popout Space still does. Mounted beside another Space it would
 * be a second owner of that Space's panes and layout.
 */
export function deckSpaces<T extends { id: string; kind?: string }>(
  spaces: readonly T[],
  activeSpaceId: string | undefined,
): readonly T[] {
  return spaces.filter(
    (space) => space.kind !== "popout" || space.id === activeSpaceId,
  );
}
