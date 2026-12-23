export declare const AGENT_LOGIN_FAILURES: readonly string[];
export declare const OWN_LOGIN_REFUSALS: Readonly<Record<string, string>>;
export declare const RESUME_LOGIN_REFUSALS: Readonly<Record<string, string>>;
export declare function ownLoginFailure(code: unknown): string | undefined;
export declare function resumeLoginFailure(reasonCode: unknown): string | undefined;
export declare function clearsBySwitchingAgain(failure: unknown): boolean;
export declare const PREPARATION_CHECK_WORDS: Readonly<Record<string, string>>;
export declare function ownLoginWords(failure: unknown, check: unknown): string | undefined;
export declare function preparationCheck(check: unknown): string | undefined;
