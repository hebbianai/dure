export declare const SHARING_NOT_AGREED: "account_switch_shares_conversations";
export declare function isSharingRefusal(code: unknown): boolean;
export declare function sharingRefusalSentence(error: {
  readonly code: string;
  readonly message: string;
}): string | undefined;
