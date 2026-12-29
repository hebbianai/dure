/**
 * The one prompt a phone holds for an agent until it can take it (#361).
 *
 * # Why a queue on the phone
 *
 * The composer is always enabled (founder decision on #361). The computer
 * writes a prompt while the agent is idle with no attention raised, and —
 * where it offers that (`prompt_while_working`, #863) — during a turn the
 * program itself reports working, as typed input the agent takes up at its
 * next step. A prompt sent at any other time is held here — one per session,
 * persisted so it survives the app closing — and delivered with
 * `AgentPromptV1` when the attached session can take it ([`PromptAdmission`]).
 * It is delivered only while the app is open on that session; a queue the
 * computer holds is milestone 2.
 *
 * # Which refusals keep it
 *
 * `not_idle`, `attention_pending` and `probe_timeout` say "not now": the
 * prompt stays queued and goes again at the next idle report. Every other
 * refusal stops it and gives the text back to the composer with the reason —
 * above all `identity_changed`, because a prompt is never delivered into a
 * conversation other than the one it was written for.
 *
 * # Never twice by itself
 *
 * A failed delivery keeps the prompt only when the failure proves nothing was
 * written: the computer could not be reached before the prompt went out
 * ([`NOT_SENT_CODES`]). Anything else — an answer lost after the prompt went
 * out (`unknown`), a command error this build does not know to be harmless —
 * gives the text back with a note to check the conversation first. Text given
 * back stays stored until the person sends or clears it, so closing the app
 * does not lose it either.
 *
 * # Pictures
 *
 * A prompt may carry pictures (#1749): up to five, kept with its text through
 * every step above — queued, added to, sent, given back. The text is stored
 * here, with how many pictures there were. The pictures are held in memory
 * while the app runs, and kept in a picture store (`keepPicturesIn`,
 * keptPictures.ts) that outlives it. An app opened again finds them there; a
 * set the store did not keep is gone, and the text comes back saying so
 * (`pictures_lost`).
 */

import { agentDraft, type ReplyKey } from "./personalKept";
import { isCommandError } from "./commandError";
import type { ConversationRefusal } from "./conversationRefusalWire";
import type { AgentPromptAnswer } from "./agentPromptCommands";
import { MAX_PROMPT_PICTURES, type PromptPicture } from "./promptPictures";

/** The protocol's `MAX_AGENT_PROMPT_BYTES`: one prompt rides in the greeting. */
export const MAX_AGENT_PROMPT_BYTES = 3 * 1024;

/** How two prompts are joined when a second send adds to the queued one. */
const QUEUE_JOINER = "\n\n";

export type PromptProblem =
  | { readonly kind: "empty" }
  | { readonly kind: "control" }
  | { readonly kind: "pictures"; readonly limit: number }
  | { readonly kind: "too_long"; readonly bytes: number; readonly limit: number };

export type NormalizedPrompt =
  | { readonly ok: true; readonly text: string }
  | { readonly ok: false; readonly problem: PromptProblem };

/** Unicode `Cc` other than line feed and tab: what Rust's `char::is_control` refuses. */
// biome-ignore lint/suspicious/noControlCharactersInRegex: the control characters are what it matches.
const CONTROL = /[\u0000-\u0008\u000b-\u001f\u007f-\u009f]/;

/**
 * The protocol's `normalize_agent_prompt`, applied before a prompt is queued so
 * the person learns at once what the computer would refuse later. Beside
 * pictures the words may be empty (`normalize_text_beside_images`).
 */
export function normalizePrompt(text: string, hasPictures = false): NormalizedPrompt {
  const normalized = text.replace(/\r\n?/g, "\n");
  if (normalized.trim() === "") {
    return hasPictures ? { ok: true, text: "" } : { ok: false, problem: { kind: "empty" } };
  }
  if (CONTROL.test(normalized)) return { ok: false, problem: { kind: "control" } };
  const bytes = new TextEncoder().encode(normalized).length;
  if (bytes > MAX_AGENT_PROMPT_BYTES) {
    return { ok: false, problem: { kind: "too_long", bytes, limit: MAX_AGENT_PROMPT_BYTES } };
  }
  return { ok: true, text: normalized };
}

/** The process and conversation a prompt was written for. */
export interface PromptTarget {
  readonly terminalEpoch: string;
  /** Absent when no transcript had named the conversation yet. */
  readonly conversationId?: string;
}

/** Why the last attempt left the prompt queued. */
type QueueWait = "not_idle" | "attention_pending" | "probe_timeout" | "unreachable";

export interface QueuedPrompt {
  readonly text: string;
  /** Sent with the text, in order; absent when there are none. */
  readonly pictures?: readonly PromptPicture[];
  readonly target: PromptTarget;
  readonly queuedAtMs: number;
  /** Not persisted: it describes the attempt this app made. */
  readonly wait?: QueueWait;
  /**
   * Loaded from storage while it was marked as being delivered: the app went
   * away mid-delivery, so the computer may have written it. Never delivered
   * again by itself.
   */
  readonly interrupted?: boolean;
}

export type Enqueued =
  | { readonly kind: "queued"; readonly prompt: QueuedPrompt; readonly added: boolean }
  | { readonly kind: "invalid"; readonly problem: PromptProblem };

/** Two prompts' words as one, the earlier first; empty words add nothing. */
function joinText(earlier: string, later: string): string {
  if (earlier === "") return later;
  return later === "" ? earlier : `${earlier}${QUEUE_JOINER}${later}`;
}

/** `pictures` as a prompt's field: absent when there are none. */
function withPictures(pictures: readonly PromptPicture[] | undefined): { pictures?: readonly PromptPicture[] } {
  return pictures && pictures.length > 0 ? { pictures } : {};
}

/**
 * Queue `draft` with its `pictures`. With a prompt already queued, the draft
 * is added to it — one queued prompt per session, and nothing dropped. When
 * the two together are too long or hold more than five pictures, nothing
 * changes and the draft stays where it was.
 *
 * The queued prompt keeps the target it was written for.
 */
export function enqueuePrompt(
  existing: QueuedPrompt | undefined,
  draft: string,
  target: PromptTarget,
  nowMs: number,
  pictures: readonly PromptPicture[] = [],
): Enqueued {
  const own = normalizePrompt(draft, pictures.length > 0);
  if (!own.ok) return { kind: "invalid", problem: own.problem };
  const allPictures = [...(existing?.pictures ?? []), ...pictures];
  if (allPictures.length > MAX_PROMPT_PICTURES) {
    return { kind: "invalid", problem: { kind: "pictures", limit: MAX_PROMPT_PICTURES } };
  }
  if (!existing) {
    return {
      kind: "queued",
      added: false,
      prompt: { text: own.text, target, queuedAtMs: nowMs, ...withPictures(allPictures) },
    };
  }
  const combined = normalizePrompt(joinText(existing.text, own.text), allPictures.length > 0);
  if (!combined.ok) return { kind: "invalid", problem: combined.problem };
  return {
    kind: "queued",
    added: true,
    prompt: {
      text: combined.text,
      target: existing.target,
      queuedAtMs: existing.queuedAtMs,
      ...withPictures(allPictures),
    },
  };
}

/** Put the queued prompt back into the composer, in front of what is typed there. */
export function editQueuedPrompt(queued: QueuedPrompt, draft: string): string {
  return returnToComposer(queued.text, draft);
}

/** Text given back to the composer never replaces a draft; it goes in front of it. */
export function returnToComposer(text: string, draft: string): string {
  return draft.trim() === "" ? text : joinText(text, draft);
}

/** What the attached agent is doing, as far as sending a prompt goes. */
export type AgentReadiness = "idle" | "working" | "attention" | "starting" | "exited" | "unknown";

/**
 * When the attached agent takes a prompt from the phone: at an idle prompt,
 * during its turn (`while_working`), or not now.
 */
export type PromptAdmission = "idle" | "while_working" | "later";

/**
 * Deliver now: something is queued, nothing is in flight, and the agent takes
 * it. During a turn runtime records arrive with every step, so a prompt the
 * computer kept ("not now") goes again once the retry floor came due
 * (`retry`) or at idle, not on each record.
 */
export function deliveryDue(
  queued: QueuedPrompt | undefined,
  admission: PromptAdmission,
  inFlight: boolean,
  retry = false,
): boolean {
  if (queued === undefined || inFlight) return false;
  if (admission === "idle") return true;
  return admission === "while_working" && (queued.wait === undefined || retry);
}

/** The refusals that mean "not now" (founder decision on #361). */
const RETRYABLE_REFUSALS: ReadonlySet<ConversationRefusal> = new Set([
  "not_idle",
  "attention_pending",
  "probe_timeout",
]);

/** Why a prompt came back to the composer. */
export type ReturnReason =
  | ConversationRefusal
  /** It may have been written: check the conversation before sending again. */
  | "uncertain"
  /** The app closed and opened again: its pictures were not kept. */
  | "pictures_lost"
  /** Both: the app closed while it was being sent, so it may have been written, without its pictures. */
  | "uncertain_pictures_lost";

function unconfirmed(reason: ReturnReason | undefined) {
  return reason === "uncertain" || reason === "uncertain_pictures_lost";
}

export type Delivery =
  | { readonly kind: "sent"; readonly text: string; readonly waiting?: true }
  | { readonly kind: "kept"; readonly prompt: QueuedPrompt }
  | ({ readonly kind: "returned"; readonly text: string } & Returned);

/** Why a prompt came back and, past the computer's picture limit, when this
 * phone may send pictures again. */
export interface Returned {
  readonly reason: ReturnReason;
  readonly retryAtMs?: number;
}

/** The longest wait a computer's picture limit gives: its count covers an
 * hour (`PASTE_PACE`). A longer one is no wait this phone can tell. */
const LONGEST_PICTURE_WAIT_MS = 60 * 60_000;

/** When pictures may go again, counted from when the answer arrived. */
function retryAt({ code, retry_after_ms: wait }: AgentPromptAnswer, nowMs: number): { retryAtMs?: number } {
  const known = code === "rate_limited" && typeof wait === "number" && wait >= 0 && wait <= LONGEST_PICTURE_WAIT_MS;
  return known ? { retryAtMs: nowMs + wait } : {};
}

/** Those two alone, the moment only when there is one. */
export function returnedOf({ reason, retryAtMs }: Returned): Returned {
  return retryAtMs === undefined ? { reason } : { reason, retryAtMs };
}

/** What is given back to the composer, and why. */
interface GivenBack extends Returned {
  readonly text: string;
  readonly pictures?: readonly PromptPicture[];
}

export type DeliveryResult =
  | { readonly kind: "answer"; readonly answer: AgentPromptAnswer }
  | { readonly kind: "error"; readonly error: unknown };

/**
 * The command errors that prove a prompt was not written and may be tried
 * again: `hub_agent_prompt` returns them only from dialing the computer or
 * from writing the greeting, before the computer could act on it, or for a
 * prompt with pictures from its ack or its pictures, before the computer
 * holds them all; and `ssh_agent_prompt` returns `server_unreachable` only
 * when the SSH connection to the server failed.
 */
export const NOT_SENT_CODES: ReadonlySet<string> = new Set([
  "hub_unreachable",
  "hub_computer_offline",
  "server_unreachable",
]);

/** What one delivery attempt did with the queued prompt. */
export function settleDelivery(prompt: QueuedPrompt, result: DeliveryResult, nowMs = Date.now()): Delivery {
  if (result.kind === "error") {
    if (isCommandError(result.error) && NOT_SENT_CODES.has(result.error.code)) {
      return { kind: "kept", prompt: { ...prompt, wait: "unreachable" } };
    }
    // Anything else might have happened after the prompt went out.
    return { kind: "returned", text: prompt.text, reason: "uncertain" };
  }
  const { answer } = result;
  switch (answer.state) {
    case "waiting":
      return { kind: "sent", text: prompt.text, waiting: true };
    case "written_to_pty":
      return { kind: "sent", text: prompt.text };
    case "unknown":
      return { kind: "returned", text: prompt.text, reason: "uncertain" };
    case "refused": {
      const code: ConversationRefusal = answer.code ?? "unknown";
      if (RETRYABLE_REFUSALS.has(code)) {
        return { kind: "kept", prompt: { ...prompt, wait: code as QueueWait } };
      }
      return { kind: "returned", text: prompt.text, reason: code, ...retryAt(answer, nowMs) };
    }
    default:
      return { kind: "returned", text: prompt.text, reason: "unknown" };
  }
}

/** The queue after a delivery, given what it holds now. */
export interface QueueAfterDelivery {
  readonly queued?: QueuedPrompt;
  readonly sent?: string;
  readonly returned?: GivenBack;
}

/**
 * What a send during the delivery of `delivered` added to it in `now`: the
 * words after the delivered ones and the pictures after the delivered ones.
 * Undefined when nothing was added, or `now` does not start with `delivered`.
 */
function addedTo(
  delivered: QueuedPrompt,
  now: QueuedPrompt,
): { readonly text: string; readonly pictures: readonly PromptPicture[] } | undefined {
  if (now === delivered) return undefined;
  const prefix = `${delivered.text}${QUEUE_JOINER}`;
  const text = delivered.text === "" || now.text === delivered.text
    ? now.text.slice(delivered.text.length)
    : now.text.startsWith(prefix)
      ? now.text.slice(prefix.length)
      : undefined;
  const sentPictures = delivered.pictures ?? [];
  const nowPictures = now.pictures ?? [];
  if (text === undefined || sentPictures.some((picture, index) => nowPictures[index] !== picture)) return undefined;
  const pictures = nowPictures.slice(sentPictures.length);
  return text === "" && pictures.length === 0 ? undefined : { text, pictures };
}

/**
 * Apply a settled delivery to the queue as it stands now.
 *
 * A send during the delivery added to the prompt in flight (`enqueuePrompt`),
 * so `current` may be longer than `delivered`. What was added stays queued
 * when the delivered part was sent, and goes back with it when it was not.
 */
export function afterDelivery(
  delivered: QueuedPrompt,
  current: QueuedPrompt | undefined,
  delivery: Delivery,
): QueueAfterDelivery {
  const now = current ?? delivered;
  const added = addedTo(delivered, now);
  switch (delivery.kind) {
    case "kept":
      return { queued: { ...now, wait: delivery.prompt.wait } };
    case "sent": {
      const rest: QueuedPrompt | undefined = added === undefined
        ? undefined
        : { text: added.text, target: now.target, queuedAtMs: now.queuedAtMs, ...withPictures(added.pictures) };
      return { sent: delivery.text, ...(rest ? { queued: rest } : {}) };
    }
    case "returned":
      return { returned: { text: now.text, ...withPictures(now.pictures), ...returnedOf(delivery) } };
  }
}

// ── Persistence ─────────────────────────────────────────────────────────────

/** Where queued prompts are kept on this phone, one per session. */
export const CHAT_QUEUE_STORAGE_KEY = "dure.chat.queue.v1";

/** The session a queued prompt belongs to: computer, box, workspace, session. */
export function queueKey(
  hubId: string,
  boxId: string,
  workspaceId: string,
  sessionId: string,
): string {
  return JSON.stringify([hubId, boxId, workspaceId, sessionId]);
}

/**
 * The same for a session on a server this phone reaches over SSH. Its own
 * shape, so it can never name a computer's session.
 */
export function serverQueueKey(serverId: string, workspaceId: string, sessionId: string): string {
  return JSON.stringify(["ssh", serverId, workspaceId, sessionId]);
}

/**
 * What one session has stored: a queued prompt, or what was given back to
 * the composer. `picturesLost` says it had pictures this run no longer holds.
 */
export type ChatEntry =
  | { readonly kind: "queued"; readonly prompt: QueuedPrompt; readonly picturesLost?: true }
  | (GivenBack & { readonly kind: "returned"; readonly picturesLost?: true });

/** Restore the single terminal slot. An interrupted prompt belongs back
 * in the box unless a live delivery is still waiting for its receipt. */
export function reopenPrompt(
  entry: ChatEntry | undefined, inFlight: QueuedPrompt | undefined,
  giveBack: (text: string, why: Returned, pictures?: readonly PromptPicture[]) => void,
): QueuedPrompt | undefined {
  if (inFlight) {
    if (entry?.kind !== "queued") return inFlight;
    const { text, pictures, target, queuedAtMs } = entry.prompt;
    return { text, ...(pictures ? { pictures } : {}), target, queuedAtMs };
  }
  if (entry?.kind === "returned") giveBack(entry.text, entry, entry.pictures);
  if (entry?.kind !== "queued") return undefined;
  const { prompt, picturesLost } = entry;
  if (!prompt.interrupted && !picturesLost) return prompt;
  const reason = prompt.interrupted ? (picturesLost ? "uncertain_pictures_lost" : "uncertain") : "pictures_lost";
  giveBack(prompt.text, { reason }, prompt.pictures);
  return undefined;
}

/** A queued prompt owns the terminal's only storage slot. While it waits,
 * the visible composer keeps edits in the same paired draft as the tap.
 * Retire only the replies actually shown, once the terminal has them. */
export function terminalReplies(owner: ReplyKey | undefined, storage: QueueStorage | undefined, key: string) {
  const box = owner && agentDraft(owner);
  // The terminal sends ordinary prompt text. These IDs stay with the local
  // draft only, so another tap cannot insert an already displayed reply.
  const initial = storage && readStored(storage).prompts[key];
  const presses = new Set<string>();
  if (initial?.kind === "returned" && Array.isArray(initial.pressIds)) {
    for (const id of initial.pressIds) if (typeof id === "string") presses.add(id);
  }
  let shown = 0;

  function retire() {
    const rest = box?.read()?.replies?.slice(shown);
    box?.write({ text: "", replies: rest });
    shown = 0;
  }

  return {
    restore(giveBack: (text: string, why: Returned) => void, reason?: ReturnReason) {
      const waiting = box?.read()?.replies;
      if (!waiting || shown >= waiting.length) return;
      const fresh = waiting.slice(shown).filter(({ clientId }) => !clientId || !presses.has(clientId));
      shown = waiting.length;
      if (!fresh.length) return retire();
      for (const reply of fresh) if (reply.clientId) presses.add(reply.clientId);
      const text = fresh.map((reply) => reply.edited ?? reply.text).filter(Boolean).join(QUEUE_JOINER);
      const incoming = fresh.some((reply) => reply.uncertain) ? "uncertain" : "unknown";
      giveBack(text, { reason: unconfirmed(reason) ? reason : incoming });
    },
    save(text: string, why: Returned, pictures: readonly PromptPicture[], queued: boolean) {
      if (!text.trim()) presses.clear();
      if (queued) {
        if (!shown) return;
        if (!text.trim()) return retire();
        // Keep every press for putBack, with one edit for the combined text.
        const replies = box?.read()?.replies?.map((reply, i) =>
          i < shown ? { ...reply, edited: i === 0 ? text : "", uncertain: unconfirmed(why.reason) } : reply);
        box?.write({ text: "", replies });
        return;
      }
      saveReturnedDraft(storage, key, text, why.reason, pictures, why.retryAtMs, [...presses]);
      if (!shown) return;
      const saved = loadChatEntry(storage, key);
      if (!text.trim() || (saved?.kind === "returned" && saved.text === text)) retire();
    },
    queued(prompt: QueuedPrompt) {
      presses.clear();
      if (!shown) return;
      const saved = loadChatEntry(storage, key);
      if (saved?.kind === "queued" && saved.prompt.text === prompt.text) retire();
    },
  };
}

type StoredEntry =
  | {
      kind: "queued";
      text: string;
      target: PromptTarget;
      queuedAtMs: number;
      /** Written just before a delivery starts and cleared when it settles. */
      sending?: true;
      /** The ids of the pictures it holds (`held`); an older build kept a count. */
      pictures?: readonly string[] | number;
    }
  | { kind: "returned"; text: string; reason: string; pressIds?: readonly string[]; retryAtMs?: number; pictures?: readonly string[] | number };

interface StoredQueue {
  readonly version: 1;
  /** Until IndexedDB catches up, a moved entry's pictures may still be there. */
  readonly prompts: Record<string, StoredEntry & { picturesFrom?: string }>;
}

type QueueStorage = Pick<Storage, "getItem" | "setItem" | "removeItem">;

/**
 * The pictures of each stored entry, by storage and session, for as long as
 * the app runs. Pictures are too large for this storage; it keeps their ids.
 */
const held = new WeakMap<QueueStorage, Map<string, readonly PromptPicture[]>>();

/** Where the pictures of stored entries outlive the app (keptPictures.ts). */
export interface PictureStore {
  readAll(): Promise<ReadonlyMap<string, readonly PromptPicture[]>>;
  put(key: string, pictures: readonly PromptPicture[]): Promise<void>;
  remove(key: string): Promise<void>;
}

/** Each storage's picture store, and the last write to it: writes go in order. */
const mirrors = new WeakMap<QueueStorage, { readonly store: PictureStore; written: Promise<void> }>();

/**
 * Write `key`'s pictures (none: remove them) to the storage's picture store,
 * unless the phone forgot in the meantime.
 */
function mirror(storage: QueueStorage, key: string, pictures: readonly PromptPicture[] | undefined): void {
  const kept = mirrors.get(storage);
  if (!kept) return;
  kept.written = kept.written
    .then(() => {
      if (mirrors.get(storage) !== kept) return undefined;
      return pictures ? kept.store.put(key, pictures) : kept.store.remove(key);
    })
    // A set the store could not keep is held for this run only; one it could
    // not remove goes at the next start, where no stored entry names its ids.
    .catch(() => undefined);
}

/**
 * Take back the pictures `store` kept for `storage`'s entries from an earlier
 * run, then keep each later change there. A kept set no stored entry names
 * is removed, and a set this run holds already is written. With `abandoned`
 * past its deadline, nothing is taken back: the app opened without them.
 * Never rejects.
 */
export async function keepPicturesIn(
  storage: QueueStorage,
  store: PictureStore,
  abandoned: () => boolean = () => false,
): Promise<void> {
  let kept: Map<string, readonly PromptPicture[]>;
  try {
    kept = new Map(await store.readAll());
  } catch {
    kept = new Map();
  }
  mirrors.set(storage, { store, written: Promise.resolve() });
  const taking = !abandoned();
  const prompts = readStored(storage).prompts;
  const pictures = heldIn(storage);
  // A handover moves the queue synchronously. Recover its exact set before
  // removing orphaned picture keys if the app closed between the two writes.
  for (const [key, entry] of Object.entries(prompts)) {
    if (!taking || !entry?.picturesFrom || pictures.has(key)) continue;
    const set = kept.get(entry.picturesFrom);
    if (set && idsOf(set) === storedIds(entry) && idsOf(kept.get(key)) !== idsOf(set)) {
      mirror(storage, key, set);
      kept.set(key, set);
    }
  }
  for (const [key, set] of kept) {
    if (pictures.has(key)) continue;
    if (idsOf(set) !== storedIds(prompts[key])) mirror(storage, key, undefined);
    else if (taking) pictures.set(key, set);
  }
  for (const [key, set] of pictures) {
    if (idsOf(kept.get(key)) !== idsOf(set)) mirror(storage, key, set);
  }
}

/** Whether any stored entry names pictures: only then is there a set to take back. */
export function storedEntriesNamePictures(storage: QueueStorage): boolean {
  return Object.values(readStored(storage).prompts).some((entry) => storedIds(entry) !== "");
}

/** The phone forgets: no picture is held for `storage`, or written for it, any more. */
export function forgetHeldPictures(storage: QueueStorage): void {
  held.delete(storage);
  mirrors.delete(storage);
}

function heldIn(storage: QueueStorage): Map<string, readonly PromptPicture[]> {
  let pictures = held.get(storage);
  if (!pictures) {
    pictures = new Map();
    held.set(storage, pictures);
  }
  return pictures;
}

function readStored(storage: QueueStorage): StoredQueue {
  try {
    const raw = storage.getItem(CHAT_QUEUE_STORAGE_KEY);
    if (!raw) return { version: 1, prompts: {} };
    const value: unknown = JSON.parse(raw);
    if (
      typeof value === "object" &&
      value !== null &&
      (value as StoredQueue).version === 1 &&
      typeof (value as StoredQueue).prompts === "object" &&
      (value as StoredQueue).prompts !== null
    ) {
      return value as StoredQueue;
    }
  } catch {
    // Unreadable storage holds nothing queued; the next save writes it afresh.
  }
  return { version: 1, prompts: {} };
}

/** A set's ids, one key to compare by: "" for no pictures. */
function idsOf(pictures: readonly PromptPicture[] | undefined): string {
  return JSON.stringify(pictures?.map((picture) => picture.id) ?? []).slice(1, -1);
}

/**
 * The ids a stored entry names for its pictures, in the same form; an older
 * build's count names pictures no set can match.
 */
function storedIds(value: unknown): string {
  const named = typeof value === "object" && value !== null ? (value as { pictures?: unknown }).pictures : undefined;
  if (typeof named === "number") return named > 0 ? "counted" : "";
  if (!Array.isArray(named) || !named.every((id) => typeof id === "string")) return "";
  return JSON.stringify(named).slice(1, -1);
}

function storedEntry(value: unknown, pictures: readonly PromptPicture[] | undefined): ChatEntry | undefined {
  if (typeof value !== "object" || value === null) return undefined;
  const { kind, text, target, queuedAtMs, sending, reason, retryAtMs } = value as Record<string, unknown>;
  if (typeof text !== "string") return undefined;
  const named = storedIds(value);
  const kept = named !== "" && idsOf(pictures) === named ? withPictures(pictures) : {};
  const lost = named !== "" && kept.pictures === undefined ? { picturesLost: true as const } : {};
  if (kind === "returned") {
    // A reason this build does not know still reads as "check first".
    return {
      kind: "returned",
      text,
      ...kept,
      reason: typeof reason === "string" ? (reason as ReturnReason) : "uncertain",
      ...(typeof retryAtMs === "number" ? { retryAtMs } : {}),
      ...lost,
    };
  }
  if (kind !== "queued" || typeof queuedAtMs !== "number") return undefined;
  if (typeof target !== "object" || target === null) return undefined;
  const { terminalEpoch, conversationId } = target as Record<string, unknown>;
  if (typeof terminalEpoch !== "string") return undefined;
  if (conversationId !== undefined && typeof conversationId !== "string") return undefined;
  return {
    kind: "queued",
    prompt: {
      text,
      ...kept,
      queuedAtMs,
      target: conversationId === undefined ? { terminalEpoch } : { terminalEpoch, conversationId },
      ...(sending === true ? { interrupted: true } : {}),
    },
    ...lost,
  };
}

/**
 * What one session has stored, if anything. Never throws. Text given back
 * whose pictures are gone comes with the reason that says so, and is stored
 * so: its pictures are not named again, so they cannot come back later.
 */
export function loadChatEntry(storage: QueueStorage | undefined, key: string): ChatEntry | undefined {
  if (!storage) return undefined;
  const entry = storedEntry(readStored(storage).prompts[key], heldIn(storage).get(key));
  if (entry?.kind !== "returned" || !entry.picturesLost) return entry;
  const reason: ReturnReason = unconfirmed(entry.reason) ? "uncertain_pictures_lost" : "pictures_lost";
  saveReturnedDraft(storage, key, entry.text, reason);
  return { kind: "returned", text: entry.text, reason, picturesLost: true };
}

function writeEntry(
  storage: QueueStorage | undefined,
  key: string,
  entry: StoredEntry | undefined,
  pictures: readonly PromptPicture[] = [],
): void {
  if (!storage) return;
  const prompts = { ...readStored(storage).prompts };
  const before = storedIds(prompts[key]);
  const after = entry && pictures.length > 0 ? pictures : undefined;
  const picturesFrom = prompts[key]?.picturesFrom;
  if (entry) prompts[key] = after ? {
    ...entry, pictures: after.map((picture) => picture.id),
    ...(picturesFrom && idsOf(after) === before ? { picturesFrom } : {}),
  } : entry;
  else delete prompts[key];
  if (after) heldIn(storage).set(key, after);
  else heldIn(storage).delete(key);
  // A save with the same pictures (a delivery's mark, a draft put back) writes none.
  if (idsOf(after) !== before) mirror(storage, key, after);
  writeStored(storage, prompts);
}

function writeStored(storage: QueueStorage, prompts: StoredQueue["prompts"]) {
  try {
    if (Object.keys(prompts).length === 0) storage.removeItem(CHAT_QUEUE_STORAGE_KEY);
    else storage.setItem(CHAT_QUEUE_STORAGE_KEY, JSON.stringify({ version: 1, prompts }));
  } catch {
    // A full or blocked store keeps the prompt for this run only.
  }
}

/** Change sessions in one storage write, keeping even a delivery's sending
 * mark. A restart must never find two due copies, or a gap between keys. */
export function moveChatEntry(storage: QueueStorage | undefined, from: string, to: string, target: PromptTarget) {
  if (!storage) return;
  const { prompts } = readStored(storage);
  const entry = prompts[from];
  if (!entry) return;
  const pictures = heldIn(storage);
  const set = pictures.get(from);
  delete prompts[from];
  prompts[to] = {
    ...entry,
    ...(entry.kind === "queued" ? { target } : {}),
    ...(set && from !== to ? { picturesFrom: from } : {}),
  };
  writeStored(storage, prompts);
  if (from === to || !set) return;
  pictures.set(to, set);
  pictures.delete(from);
  mirror(storage, to, set);
  mirror(storage, from, undefined);
}

/**
 * Keep (or with `undefined`, forget) one session's queued prompt. Never throws.
 *
 * `sending` marks a delivery about to start, so an app that dies before it
 * settles finds the prompt `interrupted` rather than due.
 */
export function saveQueuedPrompt(
  storage: QueueStorage | undefined,
  key: string,
  prompt: QueuedPrompt | undefined,
  sending = false,
): void {
  writeEntry(
    storage,
    key,
    prompt && {
      kind: "queued",
      text: prompt.text,
      target: prompt.target,
      queuedAtMs: prompt.queuedAtMs,
      ...(sending ? { sending: true as const } : {}),
    },
    prompt?.pictures,
  );
}

/**
 * Keep what was given back to the composer, with why, until the person sends
 * it or clears it. Empty text without pictures forgets it. Never throws.
 */
export function saveReturnedDraft(
  storage: QueueStorage | undefined,
  key: string,
  text: string,
  reason: ReturnReason,
  pictures: readonly PromptPicture[] = [],
  retryAtMs?: number,
  pressIds?: readonly string[],
): void {
  const empty = text.trim() === "" && pictures.length === 0;
  writeEntry(storage, key, empty ? undefined : {
    kind: "returned", text, ...returnedOf({ reason, retryAtMs }), ...(pressIds?.length ? { pressIds } : {}),
  }, pictures);
}
