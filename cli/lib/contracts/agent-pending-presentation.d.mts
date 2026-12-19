export interface PendingQuestionPresentation {
  id: string;
  question: string;
  header?: string;
  options: { label: string; description?: string }[];
  multiSelect: boolean;
  allowOther: boolean;
  isSecret: boolean;
}

/** A file that a request changes. Its paths are written as they are shown:
 * what nobody would see in them is written as its code. */
export interface PendingPermissionFile {
  path: string;
  change: "add" | "update" | "delete";
  /** Where the file really is, when a link leads out of the working folder. */
  target?: string;
  movedTo?: string;
  /** The same of `movedTo`. */
  movedToTarget?: string;
}

/** What a request says of the files it changes; all empty when nobody can tell
 * them. `more` counts those that are not listed. */
export interface PendingPermissionFiles {
  outside: PendingPermissionFile[];
  inside: PendingPermissionFile[];
  moreOutside: number;
  moreInside: number;
}

export interface PendingPermissionPresentation {
  title?: string;
  description?: string;
  blockedPath?: string;
  decisionReason?: string;
  files?: PendingPermissionFiles;
  /** These texts, the files and the request's `input` say everything that
   * Allow allows. A backend that predates this never says it. */
  whole?: true;
  /** Allow holds until the turn ends. Without it, Allow is for this once. */
  allowScope?: "turn";
}

/** A connector to reconnect, and the page it is done on. */
export interface PendingReconnectPresentation {
  connector: string;
  /** Where a browser goes, as the person is shown it. */
  host: string;
  url: string;
  /** Why it is needed, in the provider's words. */
  message?: string;
}

export type PendingQuestionSelections = Record<number, ReadonlySet<number>>;
export type PendingQuestionOtherAnswers = Record<number, string>;

export function parsePendingPermissionPresentation(payload: unknown): PendingPermissionPresentation;
export function permissionFilesText(files: PendingPermissionFiles): string;
export function isPendingPlanApproval(payload: unknown): boolean;
export function parsePendingQuestions(payload: unknown): PendingQuestionPresentation[] | undefined;
export function parsePendingReconnect(payload: unknown): PendingReconnectPresentation | undefined;

/** A waiting request as a reader of plain text shows it. */
export type PendingRequestPresentation =
  | { kind: "question"; questions: PendingQuestionPresentation[] | undefined; reconnect?: PendingReconnectPresentation }
  | {
      kind: "permission";
      permission: PendingPermissionPresentation;
      input?: unknown;
      toolName?: string;
      /** It asks to leave plan mode and start working. */
      plan?: true;
    };
export function pendingPresentation(request: { kind: "permission" | "question"; payload: unknown }): PendingRequestPresentation;
export function pendingRequestText(presentation: PendingRequestPresentation): string;
export function buildPendingQuestionAnswers(
  questions: readonly PendingQuestionPresentation[],
  selections: PendingQuestionSelections,
  otherAnswers: PendingQuestionOtherAnswers,
): Record<string, string> | undefined;

export interface PendingAnswerPresentation {
  decision?: "allow" | "deny";
  permission?: PendingPermissionPresentation;
  /** The connector it was about; allowing is the person's word that they
   * reconnected it. */
  reconnect?: string;
  questions: { question: string; answer: string | null }[];
}
export function presentPendingAnswer(request: { kind: "permission" | "question"; payload: unknown }, answer: unknown): PendingAnswerPresentation;
