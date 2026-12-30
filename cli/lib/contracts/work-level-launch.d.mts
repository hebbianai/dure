import type { Provider } from "./provider-catalog.mjs";
import type { ProviderNotice } from "./launch-provider.mjs";
import type { WorkLevel } from "./work-levels.mjs";

export interface WorkLevelRequest {
  readonly kind: WorkLevel;
  readonly levelRevision?: number;
  readonly providerId?: string;
  readonly executionProfile?: { kind: "provider_default" } |
    { kind: "credential_reference"; reference_id: string; credential_generation: string };
}

export type WorkLevelNotice = ProviderNotice & {
  workLevel: { kind: WorkLevel; levelRevision: number; reason: "fixed" | "plenty" | "low" | "override"; effort: string };
};

export declare function validLevelRequest(value: unknown): value is WorkLevelRequest;
export declare function readLevelSelection(wanted: unknown, actual: unknown, notice: unknown): {
  provider: Provider;
  model: string;
  effort: string;
  levelRevision: number;
  notice: WorkLevelNotice;
} | undefined;
