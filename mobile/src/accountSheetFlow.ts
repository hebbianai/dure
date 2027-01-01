/**
 * The account sheet's flow (#287, #2857): what it asks the paired computer for
 * and when, and what each answer turns the sheet into. `accountSwitch.ts` and
 * `providerMove.ts` word the answers; `accountSwitchView.ts` draws.
 */

import {
  type AccountNotice,
  accountHub,
  accountPress,
  refusalText,
  resolveAccountSwitchAnswer,
  retryKeepsPress,
} from "./accountSwitch";
import { type AccountSheet, renderAccountSheet } from "./accountSwitchView";
import { newActionId } from "./actionId";
import type { RowRoute, UnifiedRow } from "./allSessions";
import { describeError } from "./commandError";
import { hubTitle } from "./hubs";
import { type HubRow, ipc } from "./ipc";
import {
  moveNotice,
  movePress,
  moveRetryKeepsPress,
  moveSectionAfter,
  type ProviderMoveWish,
  providerMoveSection,
  SECOND_LIST_WAIT_MS,
} from "./providerMove";
import { providerMoveCommands } from "./providerMoveWire";
import type { SessionAccountChoice } from "./sessionAccountWire";

export interface AccountSheetPorts {
  readonly current: () => AccountSheet | undefined;
  /** Draws the sheet, or closes it. */
  readonly show: (sheet: AccountSheet | undefined) => void;
  readonly hubs: () => readonly HubRow[];
  /** Binds the back gesture to what is on top. */
  readonly bindBack: (back: () => void) => () => void;
  /** Reads the computers' lists again. */
  readonly refresh: () => Promise<unknown>;
  readonly showFolderQuestion: (hubId: string, operationId: string) => void;
}

/** The section as it stands: its own read may have ended during a switch. */
const moveOf = ({ stage }: AccountSheet) => (stage.kind === "ready" ? stage.move : undefined);

/** The line above the lists, which the person has to see when it appears. */
function lineOf({ stage }: AccountSheet): string | undefined {
  if (stage.kind !== "ready") return stage.kind;
  return stage.switching ? "switching" : (stage.moving ?? stage.notice?.text);
}

export function createAccountSheetFlow(ports: AccountSheetPorts) {
  /** Where the person scrolled the open sheet, which every redraw builds anew,
   * and the line it was drawn with. */
  let place: { top: number; line?: string } = { top: 0 };
  /** The newest read of the section: an older one, also of a sheet closed
   * since, is not drawn. */
  let moveReads = 0;

  /**
   * The account sheet (#287). Unlike the info sheet it does not close when
   * the row leaves the listing: a switch can replace the session, and the
   * person still has to read what happened. It closes when the computer is
   * forgotten, since nothing on it could be acted on any more.
   */
  function view(open: AccountSheet): HTMLElement | undefined {
    const hub = ports.hubs().find((candidate) => candidate.id === open.hubId);
    if (!hub) {
      queueMicrotask(() => ports.show(undefined));
      return undefined;
    }
    const close = ports.bindBack(() => ports.show(undefined));
    const confirming = open.stage.kind === "ready" && (open.stage.confirm !== undefined || open.stage.moveConfirm !== undefined);
    const cancelConfirm = () =>
      updateAccountSheet(open, (sheet) =>
        sheet.stage.kind === "ready" ? { ...sheet, stage: { ...sheet.stage, confirm: undefined, moveConfirm: undefined } } : sheet);
    // The confirmation is on top, so the back gesture dismisses it first.
    if (confirming) ports.bindBack(cancelConfirm);
    const sheetHost = renderAccountSheet(
      { session: open.title, computer: hubTitle(hub), provider: open.provider, stage: open.stage },
      {
        dismiss: close,
        reload: () => void loadSessionAccounts(open),
        choose: (choice) =>
          updateAccountSheet(open, (sheet) =>
            sheet.stage.kind === "ready" && sheet.stage.switching === undefined
              ? { ...sheet, stage: { ...sheet.stage, confirm: choice } }
              : sheet),
        cancelConfirm,
        cancelSwitch: (choice) => void switchSessionAccount(open, choice),
        confirm: () => void switchSessionAccount(open),
        chooseMove: (login) =>
          updateAccountSheet(open, (sheet) =>
            sheet.stage.kind === "ready" && !sheet.stage.switching && !sheet.stage.moving
              ? { ...sheet, stage: { ...sheet.stage, moveConfirm: login } }
              : sheet),
        confirmMove: () => {
          const login = open.stage.kind === "ready" ? open.stage.moveConfirm : undefined;
          if (login) void moveToProvider(open, { kind: "move", login });
        },
        cancelMove: () => void moveToProvider(open, { kind: "cancel" }),
        reloadMove: () => void reloadProviderMove(open),
      },
    );
    keepPlace(sheetHost, lineOf(open));
    return sheetHost;
  }

  /** Puts a redrawn sheet back where the person had it, or at the top for a
   * line that just appeared there. */
  function keepPlace(host: HTMLElement, line: string | undefined): void {
    const panel = host.querySelector<HTMLElement>(".sheet__panel");
    if (!panel) return;
    place = { top: line !== undefined && line !== place.line ? 0 : place.top, line };
    const { top } = place;
    // It has a height, and so a place, once it is in the page.
    queueMicrotask(() => {
      panel.scrollTop = top;
      panel.addEventListener("scroll", () => {
        if (panel.isConnected) place.top = panel.scrollTop;
      }, { passive: true });
    });
  }

  function currentAccountSheet(open: AccountSheet): AccountSheet | undefined {
    const sheet = ports.current();
    return sheet?.hubId === open.hubId && sheet.rowKey === open.rowKey ? sheet : undefined;
  }

  function updateAccountSheet(open: AccountSheet, next: (sheet: AccountSheet) => AccountSheet): void {
    const sheet = currentAccountSheet(open);
    if (sheet) ports.show(next(sheet));
  }

  /** Opens a session's account switch, or nothing where no computer offers it. */
  function offer(row: UnifiedRow, routes: readonly RowRoute[]): (() => void) | undefined {
    const route = accountHub(routes);
    return route && (() => {
      const open: AccountSheet = {
        rowKey: row.key,
        sessionId: row.sessionId,
        hubId: route.hub.hubId,
        title: row.title,
        projectName: row.project || undefined,
        provider: route.session.provider_id,
        movesProvider: route.session.presentation?.providerMove === true,
        stage: { kind: "loading" },
      };
      place = { top: 0 };
      moveReads += 1;
      ports.show(open);
      void loadSessionAccounts(open);
    });
  }

  /** Reads the accounts, and the other provider's logins where the computer
   * offers one, and draws them once. `after` is what a move that just ended
   * came to: the agent may have another session and other accounts since. */
  async function loadSessionAccounts(open: AccountSheet, after?: AccountNotice): Promise<void> {
    const sheet = currentAccountSheet(open);
    if (!sheet) return;
    if (!after && open.stage.kind !== "loading") updateAccountSheet(open, (current) => ({ ...current, stage: { kind: "loading" } }));
    const { hubId, sessionId } = sheet;
    const notice = after && { notice: after };
    const moves = sheet.movesProvider ? providerMoveCommands.hubProviderMove(hubId, { kind: "read", sessionId }) : undefined;
    // Its failure is read with the section, once the accounts are there.
    moves?.catch(() => {});
    try {
      const answer = await ipc.hubSessionAccounts(hubId, sessionId);
      if (answer.outcome === "refused") {
        updateAccountSheet(open, (current) => ({ ...current, stage: { kind: "failed", message: refusalText(answer.code, answer.detail), ...(after && { after }) } }));
        return;
      }
      const move = moves && (await providerMoveSection(moves, SECOND_LIST_WAIT_MS));
      updateAccountSheet(open, (current) => ({ ...current, stage: { kind: "ready", accounts: answer.accounts, ...notice, ...(move && { move }) } }));
    } catch (error) {
      updateAccountSheet(open, (current) => ({ ...current, stage: { kind: "failed", message: describeError(error), ...(after && { after }) } }));
    }
  }

  async function reloadProviderMove(open: AccountSheet): Promise<void> {
    const sheet = currentAccountSheet(open);
    if (sheet?.stage.kind !== "ready") return;
    const { move: before } = sheet.stage;
    moveReads += 1;
    const read = moveReads;
    ports.show({ ...sheet, stage: { ...sheet.stage, move: before?.kind === "offer" ? { ...before, rereading: true } : { kind: "loading" } } });
    const move = await providerMoveSection(providerMoveCommands.hubProviderMove(sheet.hubId, { kind: "read", sessionId: sheet.sessionId }));
    updateAccountSheet(open, (current) =>
      read === moveReads && current.stage.kind === "ready" ? { ...current, stage: { ...current.stage, move } } : current);
  }

  /** Sends the confirmed move, or the Cancel of the one that waits (#2857), and
   * draws the computer's answer. Named before it is sent, as a switch is. */
  async function moveToProvider(open: AccountSheet, wish: ProviderMoveWish): Promise<void> {
    const sheet = currentAccountSheet(open);
    if (sheet?.stage.kind !== "ready" || sheet.stage.moving || sheet.stage.switching || sheet.stage.move?.kind !== "offer" || sheet.stage.move.rereading) return;
    const { accounts, move } = sheet.stage;
    const hub = ports.hubs().find((candidate) => candidate.id === sheet.hubId);
    const { key, input } = movePress(move.offer, wish);
    const actionId = sheet.press?.keep === true && sheet.press.key === key ? sheet.press.actionId : newActionId();
    ports.show({ ...sheet, press: { key, actionId, keep: true }, stage: { kind: "ready", accounts, move, moving: wish.kind } });
    try {
      const answer = await providerMoveCommands.hubProviderMove(sheet.hubId, input(sheet.sessionId, actionId));
      const operationId = answer.outcome === "asks_folder" ? answer.folder_operation_id : undefined;
      if (operationId && currentAccountSheet(open)) {
        // Its own card in the list asks the person, here as for a start.
        ports.show(undefined);
        ports.showFolderQuestion(sheet.hubId, operationId);
        return;
      }
      const notice = moveNotice(move.offer, wish, answer, sheet.title, hub ? hubTitle(hub) : "");
      const press = { key, actionId, keep: moveRetryKeepsPress(answer) };
      // The agent runs on another provider or in another session than the lists
      // were read for: both are read again before anything can be pressed.
      if (answer.provider && answer.provider !== move.offer.from_provider && !answer.session_id) {
        // The computer doesn't know the new session yet: no list stands.
        updateAccountSheet(open, (current) => ({ ...current, press, provider: answer.provider, stage: { kind: "failed", ...(notice && { after: notice }) } }));
      } else if ((answer.provider && answer.provider !== move.offer.from_provider) || (answer.session_id && answer.session_id !== sheet.sessionId)) {
        updateAccountSheet(open, (current) => ({ ...current, press, sessionId: answer.session_id ?? current.sessionId, provider: answer.provider ?? current.provider }));
        await loadSessionAccounts(open, notice);
      } else {
        updateAccountSheet(open, (current) => ({
          ...current,
          press,
          stage: { kind: "ready", accounts, ...(notice && { notice }), move: moveSectionAfter(move, answer) },
        }));
      }
      if (answer.outcome !== "refused") void ports.refresh();
    } catch (error) {
      updateAccountSheet(open, (current) => ({ ...current, stage: { kind: "ready", accounts, move, notice: { tone: "error", text: describeError(error) } } }));
    }
  }

  /**
   * Send the confirmed switch, or the press that takes a waiting one back, and draw the computer's answer.
   *
   * The press is named and stored before it is sent. A lost answer leaves the
   * list as it was with the error said, and pressing the same account again
   * reaches the computer under the same name.
   */
  async function switchSessionAccount(open: AccountSheet, pressed?: SessionAccountChoice): Promise<void> {
    const sheet = currentAccountSheet(open);
    if (sheet?.stage.kind !== "ready") return;
    const target = pressed ?? sheet.stage.confirm;
    if (!target) return;
    const hub = ports.hubs().find((candidate) => candidate.id === sheet.hubId);
    const { accountId, key, confirmOutsideProject, notice } = accountPress(sheet.stage.accounts, target, { computer: hub ? hubTitle(hub) : undefined, project: sheet.projectName });
    const actionId = sheet.press?.keep === true && sheet.press.key === key
      ? sheet.press.actionId
      : newActionId();
    const { accounts, move } = sheet.stage;
    const press = { key, actionId, keep: true };
    // Reopening even the same row starts a new sheet. Redrawing the other
    // provider's section preserves this press.
    const pending = () => currentAccountSheet(open)?.press === press;
    ports.show({
      ...sheet,
      press,
      stage: { kind: "ready", accounts, move, switching: target },
    });
    try {
      const answer = await ipc.hubSwitchSessionAccount(sheet.hubId, sheet.sessionId, actionId, accountId, confirmOutsideProject);
      // The row's account line comes from the catalog, also once the sheet is
      // closed: ask for it again.
      if (answer.outcome !== "refused") void ports.refresh();
      if (!pending()) return;
      const { sessionId, ...next } = await resolveAccountSwitchAnswer({
        answer, accounts, accountId, confirmOutsideProject, notice,
        reloadAccounts: () => ipc.hubSessionAccounts(sheet.hubId, sheet.sessionId),
      });
      if (!pending()) return;
      updateAccountSheet(open, (current) => ({
        ...current,
        sessionId: sessionId ?? current.sessionId,
        press: { key, actionId, keep: retryKeepsPress(answer) },
        stage: { kind: "ready", ...next, move: moveOf(current) },
      }));
      // A switch that waits or was taken back changes what else may be asked.
      if ((move && answer.outcome !== "refused") || (sheet.movesProvider && sessionId && sessionId !== sheet.sessionId)) {
        void reloadProviderMove(open);
      }
    } catch (error) {
      if (!pending()) return;
      updateAccountSheet(open, (current) => ({
        ...current,
        stage: { kind: "ready", accounts, move: moveOf(current), notice: { tone: "error", text: describeError(error) } },
      }));
    }
  }

  return { view, offer };
}
