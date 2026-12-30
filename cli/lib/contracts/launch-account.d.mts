export declare function accountChoiceCapability(
  profile: { kind: string } | undefined, worktree?: { kind: string }, choice?: AccountChoice,
): "agent_spawn.account_choice.v1" | "agent_spawn.account_choice.v2" | "agent_spawn.account_choice.v3";
export type AccountChoice = "automatic" | "app_selected" | "fixed";
export declare const UNPICKED_ACCOUNT_CHOICES: readonly AccountChoice[];
export type AccountLimit = { window: "5h" | "weekly" | "usage"; scope?: string; resetsAtMs: number };
export declare function validAccountLimit(limit: unknown): limit is AccountLimit;
export declare function validAccountLimit(limit: unknown, options: { allowUnknownReset: boolean }): boolean;
export type AccountNotice =
  | { reason: "planned" }
  | { reason: "first"; leftPercent: number; resetsAtMs?: number }
  | {
      reason: "limit";
      limit: AccountLimit;
      alternative?: string;
    };
export declare function validAccountNotice(notice: unknown, choice: AccountChoice): notice is AccountNotice;
export declare function allowsLaunchAccountChange(
  choice: AccountChoice, notice: AccountNotice | undefined,
  worktree: { kind: string; environmentId?: string } | undefined,
  selected: { kind: string; reference_id?: string }, chosen: { kind: string; reference_id?: string },
): boolean;
