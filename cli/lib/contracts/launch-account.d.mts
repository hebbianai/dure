export declare const ACCOUNT_CHOICE: "agent_spawn.account_choice.v1";
export type AccountChoice = "app_selected" | "fixed";
export type AccountLimit = { window: "5h" | "weekly" | "usage"; scope?: string; resetsAtMs: number };
export declare function validAccountLimit(limit: unknown): limit is AccountLimit;
export type AccountNotice =
  | { reason: "planned" }
  | {
      reason: "limit";
      limit: AccountLimit;
      alternative?: string;
    };
export declare function validAccountNotice(notice: unknown, choice: AccountChoice): notice is AccountNotice;
