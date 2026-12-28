export interface AccountFolderEntries {
  readonly names: readonly string[];
  readonly more: number;
}
export declare function accountFolderEntries(text: unknown): AccountFolderEntries | undefined;
export declare function accountFolderSentence(refusal?: { code?: unknown; message?: unknown }): string | undefined;
export declare function firstSetupLogin(fields: { accountName?: unknown; accountId?: unknown; detail?: unknown }): string | undefined;
