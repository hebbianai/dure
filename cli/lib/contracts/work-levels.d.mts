export declare const AUTO_HELP: string;
export declare const workLevels: readonly ["hard", "medium", "easy"];
export type WorkLevel = (typeof workLevels)[number];
export declare const WORK_LEVEL_HELP: Readonly<Record<WorkLevel, string>>;

export type WorkEffort =
  | { readonly kind: "fixed"; readonly value: string }
  | { readonly kind: "auto"; readonly low: string; readonly high: string };

/** Saved effort data is open to future modes. Narrow it only when using it. */
export interface WorkChoice {
  readonly [key: string]: unknown;
  readonly providerId: string;
  readonly model: string;
  readonly effort: { readonly kind: string; readonly [key: string]: unknown };
}
export type WorkLists = Partial<Record<WorkLevel, readonly WorkChoice[]>> & { readonly [level: string]: readonly WorkChoice[] | undefined };
export interface WorkLevelsV1 {
  readonly [key: string]: unknown;
  readonly levelRevisions: Readonly<Record<WorkLevel, number> & Record<string, number>>;
  readonly schemaVersion: 1;
  readonly revision: number;
  readonly levels: WorkLists;
}
export interface WorkLevelEditV1 {
  readonly schemaVersion: 1;
  readonly expectedRevision: number;
  readonly level: WorkLevel;
  readonly change: { readonly kind: "set"; readonly choices: readonly WorkChoice[] } | { readonly kind: "reset" };
}
export declare function validChoice(value: unknown): value is WorkChoice;
export declare function validWorkLevels(value: unknown): value is WorkLevelsV1;
