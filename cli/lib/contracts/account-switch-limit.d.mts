import type { AccountLimit } from "./launch-account.mjs";

export declare const USAGE_OBSERVATION_FRESH_FOR_SECONDS: number;
type Model = string | null | undefined;
export declare function quotaGroupForModel(model: Model, groups: readonly string[]): string | null;
export declare function fullGroupWindow(usage: unknown, model: Model, nowMs: number):
  { group: string; resetsAtMs: number } | null;
export declare function fullAccountWindow(usage: unknown, model: Model, nowMs: number): AccountLimit | null;
