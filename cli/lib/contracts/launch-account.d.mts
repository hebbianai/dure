export declare const ACCOUNT_CHOICE: "agent_spawn.account_choice.v1";
export type AccountChoice = "app_selected" | "fixed";
export type AccountNotice =
  | { reason: "planned" }
  | {
      reason: "limit";
      limit: { window: "5h" | "weekly" | "usage"; scope?: string; resetsAtMs: number };
      alternative?: string;
    };
export declare function validAccountNotice(notice: unknown, choice: AccountChoice): notice is AccountNotice;
