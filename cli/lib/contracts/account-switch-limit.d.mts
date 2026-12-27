import type { AccountLimit } from "./launch-account.mjs";

type Model = string | null | undefined;
export declare function quotaFamilyWord(model: Model): string | null;
export declare function quotaGroupForModel(model: Model, groups: readonly string[]): string | null;
export declare function fullGroupWindow(usage: unknown, model: Model, nowMs: number):
  { group: string; resetsAtMs: number } | null;
export declare function fullAccountWindow(usage: unknown, model: Model, nowMs: number,
  options?: { requireScopedLimit?: boolean }): AccountLimit | null;
