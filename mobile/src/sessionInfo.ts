/**
 * What the phone can say about one session row, as label/value lines. Tauri/DOM
 * 없이 시험된다.
 *
 * A row shows a title and little else, and two rows can share a title: a pane
 * the sidebar calls `claude-2` next to an agent whose name is also `claude-2`.
 * When one of them will not open, the person needs the identity the computer
 * itself uses — its hmux name, project, provider, session id — and the reason
 * the last attach was refused, to find it on the desktop or report it.
 *
 * # Only what the phone was told
 *
 * Every line comes from the listing, the laptop's placement, this phone's own
 * attach attempts or the provider’s context reading. Omit fields nobody reported.
 * A dash would make "unknown" and "none" read the same, which is the rule
 * `HubPlacement.branch` already states.
 */

import { accountSummaryText } from "./accountSwitch";
import { recoveryText } from "./agentRowText";
import { agentKey, currentRowKey, type ListingInput, type SessionSource, type UnifiedRow } from "./allSessions";
import { AGENT_CHAT_IDLE_POLL_MS } from "./agentChat";
import type { AgentChatContext } from "./agentChatTimelineWire";
import type { chatContextCommands } from "./chatContextCommands";
import { errorCode } from "./commandError";
import { contextUsage, reportsContext } from "./contextUsage";
import { t } from "./i18n";
import type { HubPlacement, HubProbeSession } from "./ipc";
import { relativeTime } from "./relativeTime";
import { RUN_STATE_LABEL, sessionRestingSince } from "./sessionRows";

/** The last attach this phone saw refused, for one session. */
interface AttachFailure {
  /** The sentence the banner showed. Not translated again — it may be the computer's. */
  readonly detail: string;
  readonly atUnixMs: number;
}

/** A Host can answer after an attach. Keep the endpoint so its refusal
 * follows the same row when the listing learns the Host's key. */
export type AttachFailures = readonly (AttachFailure & {
  readonly source: SessionSource;
  readonly sessionId: string;
})[];

export function attachFailureFor(
  failures: AttachFailures,
  input: ListingInput,
  row: Pick<UnifiedRow, "sessionId" | "key">,
): AttachFailure | undefined {
  return failures.find(({ sessionId, source }) =>
    sessionId === row.sessionId && currentRowKey(input, source, sessionId) === row.key);
}

/** A controlling attach clears the last refusal through any route to the row. */
export function withAttachResult(
  failures: AttachFailures,
  input: ListingInput,
  source: SessionSource,
  sessionId: string,
  failure?: AttachFailure,
): AttachFailures {
  if (!failure && !failures.length) return failures;
  const key = currentRowKey(input, source, sessionId);
  const rest = failures.filter((entry) =>
    entry.sessionId !== sessionId || currentRowKey(input, entry.source, sessionId) !== key);
  if (failure) return [{ source, sessionId, ...failure }, ...rest];
  return rest.length === failures.length ? failures : rest;
}

type SessionInfoFactId =
  | "status"
  | "provider"
  | "context"
  | "account"
  | "program"
  | "name"
  | "space"
  | "project"
  | "branch"
  | "folder"
  | "computer"
  | "workspace"
  | "session"
  | "lastError";

export interface SessionInfoFact {
  readonly id: SessionInfoFactId;
  readonly label: string;
  readonly value: string;
  /** An identifier someone may need to compare or paste: drawn monospaced. */
  readonly code?: true;
}

export interface SessionInfoInput {
  readonly row: UnifiedRow;
  readonly context?: AgentChatContext;
  /** A paired computer's listing of this row when it came over SSH. */
  readonly relayed?: HubProbeSession;
  /** Where the laptop's sidebar placed the session, if it published one. */
  readonly seat?: HubPlacement;
  readonly failure?: AttachFailure;
  readonly now: number;
}

/** The account is known even before the Host first lists this session
 * and the row takes its held key. The open menu and sheet stay with their agent. */
export function infoKey({ key, source }: UnifiedRow): string {
  return source.kind === "hub" && source.account ? agentKey(source) : key;
}

export interface RowInfo {
  readonly key: string;
  readonly copied?: true;
  readonly request?: { readonly route: string; readonly observed: string; readonly started: number };
  readonly loading?: true;
  readonly retry?: "next" | "idle";
  readonly context?: SessionInfoInput["context"];
}

/** Read on opening and when this agent's listing changes. The request
 * identifies this particular opening even if the same sheet opens again. */
export function readInfoContext(
  open: RowInfo,
  rows: readonly UnifiedRow[],
  read: typeof chatContextCommands.read,
  show: (info: RowInfo) => void,
): RowInfo {
  const source = rows.find((row) => infoKey(row) === open.key)?.source;
  if (source?.kind !== "hub" || !source.reachable || !source.session.agent_chat || !reportsContext(source.session.provider_id)) {
    return open.request ? { key: open.key, copied: open.copied } : open;
  }
  const { session_id: agentId, box_id: boxId, provider_id, presentation } = source.session;
  const route = JSON.stringify([source.hubId, boxId, agentId, provider_id]);
  const observed = JSON.stringify([presentation?.activityAt, presentation?.displayState]);
  const started = Date.now();
  const same = open.request?.route === route;
  if (same && open.loading) return open;
  // A model pick can leave activity unchanged. Recheck on a later listing
  // at Chat's idle pace, without giving the sheet its own timer.
  if (same && open.request && started - open.request.started < AGENT_CHAT_IDLE_POLL_MS &&
      (open.retry === "idle" || (!open.retry && open.request.observed === observed))) return open;
  const pending = {
    key: open.key, copied: open.copied, request: { route, observed, started },
    context: same ? open.context : undefined,
  };
  void read(source.hubId, { boxId, agentId }).then((answer) => {
    if ("code" in answer && answer.code === "unavailable") return show({ ...pending, retry: "next" });
    const context = "provider_id" in answer && answer.provider_id === provider_id && answer.context_usage
      ? answer : undefined;
    show({ ...pending, context });
  }, (error) => {
    // Older hubs acknowledge an unknown kind and close. Never substitute
    // a timeline read: that would silence this phone’s answer alert.
    if (errorCode(error) === "conversation_no_answer") show({ ...pending, context: undefined, retry: "idle" });
    else show({ ...pending, retry: "next" });
  });
  return { ...pending, loading: true };
}

/** The lines of the info sheet, in the order it draws them and the copy writes them. */
export function sessionInfoFacts(input: SessionInfoInput): SessionInfoFact[] {
  const { row, seat, failure, now } = input;
  const session = row.source.session;
  const listed = row.source.kind === "hub" ? row.source.session : input.relayed;
  const facts: SessionInfoFact[] = [];
  const add = (fact: SessionInfoFact): void => {
    if (fact.value.trim() !== "") facts.push(fact);
  };

  // The lifecycle word only where the label folds several into one: "Needs
  // attention" may be starting or restoring, and an unknown state has nothing
  // else to say. "Running · running" would say one thing twice.
  const lifecycle = session.lifecycle.trim();
  const restingSinceMs = row.source.reachable
    ? sessionRestingSince({ ...session, presentation: listed?.presentation })
    : undefined;
  const state = recoveryText({ restingSinceMs }, now) ?? t(RUN_STATE_LABEL[row.state]);
  const folded = row.state === "warn" || row.state === "blocked" || row.state === "unknown";
  add({
    id: "status",
    label: t("sessionInfo.status"),
    value: folded && lifecycle !== "" ? `${state} · ${lifecycle}` : state,
  });
  add({ id: "provider", label: t("sessionInfo.provider"), value: session.provider_id });
  const context = contextUsage(input.context);
  if (context && input.context?.provider_id === session.provider_id && row.source.kind === "hub" && row.source.session.agent_chat) {
    add({ id: "context", label: context.label, value: context.detail });
  }
  // Only when the computer reported one: a session without an account line is
  // not "on the default account", it is one the phone was told nothing about.
  add({ id: "account", label: t("sessionInfo.account"), value: listed ? (accountSummaryText(listed) ?? "") : "" });
  const program = session.launch_program?.trim() ?? "";
  if (program !== session.provider_id.trim()) {
    add({ id: "program", label: t("sessionInfo.program"), value: program });
  }

  const name = hmuxName(row, listed);
  if (name !== undefined && name !== row.title) {
    add({
      id: "name",
      label: t(listed?.presentation?.kind === "agent" ? "sessionInfo.agentName" : "sessionInfo.sessionName"),
      value: name,
      code: true,
    });
  }

  add({ id: "space", label: t("common.space"), value: seat?.desktop ?? "" });
  add({
    id: "project",
    label: t("sessionInfo.project"),
    value: seat?.project.trim() || (listed?.presentation?.projectName ?? ""),
  });
  add({ id: "branch", label: t("sessionInfo.branch"), value: seat?.branch ?? row.branch ?? "", code: true });
  add({ id: "folder", label: t("sessionInfo.folder"), value: listed?.presentation?.cwd ?? "", code: true });
  add({ id: "computer", label: t("sessionInfo.computer"), value: computer(row) });
  add({ id: "workspace", label: t("sessionInfo.workspace"), value: session.workspace_id, code: true });
  add({ id: "session", label: t("sessionInfo.sessionId"), value: session.session_id, code: true });

  if (failure !== undefined) {
    add({
      id: "lastError",
      label: t("sessionInfo.lastError"),
      value: t("sessionInfo.lastErrorValue", {
        when: relativeTime(failure.atUnixMs, now),
        detail: failure.detail,
      }),
    });
  }
  return facts;
}

/**
 * The sheet as plain text, for a bug report or a message to whoever runs the
 * computer. The same lines in the same order, so what was pasted matches what
 * was on the screen.
 */
export function sessionInfoText(title: string, facts: readonly SessionInfoFact[]): string {
  return [title, ...facts.map(({ label, value }) => `${label}: ${value}`)].join("\n");
}

/**
 * The name the computer's CLI knows the session by.
 *
 * A laptop listing folds its sidebar title into `session_name` and keeps the
 * hmux name aside; an SSH listing carries the hmux name as `session_name`.
 */
function hmuxName(row: UnifiedRow, listed: HubProbeSession | undefined): string | undefined {
  const name = listed?.hmux_session_name?.trim() ||
    (row.source.kind === "ssh" ? row.source.session.session_name?.trim() : undefined);
  return name && name.length > 0 ? name : undefined;
}

/** Which machine runs it and how the phone reaches it, in one line. */
function computer(row: UnifiedRow): string {
  const source = row.source;
  let where: string;
  if (source.kind === "ssh") {
    where = t("sessionInfo.computerSsh", { computer: source.serverLabel });
  } else {
    const name = source.session.box_label.trim();
    where = !name || name === source.hubLabel ? source.hubLabel
      : source.session.boxLabelHubId === source.hubId ? name
      : t("sessionInfo.computerVia", { computer: name, hub: source.hubLabel });
  }
  return source.reachable ? where : t("sessionInfo.computerOffline", { computer: where });
}
