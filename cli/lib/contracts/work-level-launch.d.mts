import type { Provider } from "./provider-catalog.mjs";
import type { ProviderNotice } from "./launch-provider.mjs";
import type { WorkLevel } from "./work-levels.mjs";

export declare const WORK_LEVEL: "agent_spawn.work_level.v1";
export declare const QUEUED_WORK_LEVEL: "agent_spawn.queue.work_level.v1";

export interface WorkLevelRequest {
  readonly kind: WorkLevel;
  readonly levelRevision?: number;
  readonly providerId?: string;
  readonly executionProfile?: { kind: "provider_default" } |
    { kind: "credential_reference"; reference_id: string; credential_generation: string };
}

export type WorkLevelNotice = ProviderNotice & {
  workLevel: { kind: WorkLevel; levelRevision: number; reason: string; effort: string };
};

export declare function validLevelRequest(value: unknown): value is WorkLevelRequest;
export declare function readLevelSelection(wanted: unknown, actual: unknown, notice: unknown, options?: { preparation: boolean }): {
  provider: Provider;
  model: string;
  effort: string;
  levelRevision: number;
  notice: WorkLevelNotice;
} | undefined;
