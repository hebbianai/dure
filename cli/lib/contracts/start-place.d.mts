export const CHOOSE_PLACE: string;
export const CLOUD_CHOICE: string;
/** Why a task stays on the computer; the other fields belong to one reason each. */
export interface StartPlaceWhy {
  reason: string;
  files?: number;
  commits?: number;
  name?: string;
  id?: string;
  code?: string;
  detail?: string;
  executionProfile?: unknown;
  picked?: readonly string[];
}
export interface RefusedStart {
  code: string;
  detail?: string;
  alternative?: string;
  executionProfile?: unknown;
  agentId: string;
  operationId: string;
}
export type ChosenPlace =
  | { kind: "cloud"; environmentId?: string; executionProfile?: unknown; leftPercent?: number; resetsAtMs?: number; setFor?: string; refused?: RefusedStart }
  | { kind: "here"; why: StartPlaceWhy };
export function chosenPlace(result: unknown): ChosenPlace | undefined;
export const UNSAID: ReadonlySet<string>;
export function refusedStart(destination: unknown): RefusedStart | undefined;
export function hereKey(idempotencyKey: string): string;
