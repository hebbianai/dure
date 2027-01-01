import type { AccountLimit } from "./launch-account.mjs";

export declare const PROVIDER_CHOICE: "agent_spawn.provider_choice.v1";
export type ProviderNotice = {
  reason: string;
  leftOut?: ProviderLogin[];
  accountName?: string | null;
  window?: AccountLimit["window"];
  leftPercent?: number;
  resetsAtMs?: number | null;
};
export type ProviderService = { providerId: string; reason: string };
export type ProviderLogin = {
  providerId: string;
  executionProfile: { kind: "provider_default" } |
    { kind: "credential_reference"; reference_id: string; credential_generation?: string | null };
  reason: string;
  accountName?: string;
  limit?: Omit<AccountLimit, "resetsAtMs"> & { resetsAtMs: number | null };
};
export declare function validProviderReason(value: unknown): value is string;
export declare function validProviderNotice(value: unknown): value is ProviderNotice;
export declare function providerRefusal(value: unknown): { logins?: ProviderLogin[]; services?: ProviderService[]; nextRoomAtMs?: number };
export declare function allFullUntil(refusal: ReturnType<typeof providerRefusal>, now: number): number | undefined;
export declare const PROVIDER_CHECKING: "agent_spawn_provider_checking";
export declare function providerCheckIncomplete(code: unknown): boolean;
export declare function waitForProviderCheck(signal?: AbortSignal): Promise<void>;
export declare function prepareWithProviderCheck<B extends object, T>(
  body: B,
  send: (body: B, remainingMs: number | undefined) => Promise<T>,
  options: {
    refusalCode: (error: unknown) => string | undefined;
    signal?: AbortSignal;
    deadlineMs?: number;
    onChecking?: () => void;
  },
): Promise<T>;
