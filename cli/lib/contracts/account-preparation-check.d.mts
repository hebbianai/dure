export interface AccountFolderEntries {
  readonly names: readonly string[];
  readonly more: number;
}
export declare const OWN_ENTRY_CHECKS: readonly [
  "credential_overlay_wrong_type",
  "credential_overlay_wrong_target",
];
export declare function isAccountFolderEntryName(name: unknown): name is string;
export declare function formatAccountFolderEntries(entries: AccountFolderEntries): string;
export declare function accountFolderEntries(text: unknown): AccountFolderEntries | undefined;
export declare function accountFolderConflictSentence(entries: AccountFolderEntries): string | undefined;
export declare function accountFolderSentence(refusal?: { code?: unknown; message?: unknown }): string | undefined;
export declare function firstSetupLogin(fields: { accountName?: unknown; accountId?: unknown; detail?: unknown }): string | undefined;
