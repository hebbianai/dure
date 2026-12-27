export const CHOOSE_PLACE: string;
/** Why a task stays on the computer; the other fields belong to one reason each. */
export interface StartPlaceWhy {
  reason: string;
  files?: number;
  commits?: number;
  name?: string;
  id?: string;
  code?: string;
  picked?: readonly string[];
}
export type ChosenPlace =
  | { kind: "cloud"; environmentId?: string; executionProfile?: unknown; leftPercent?: number; resetsAtMs?: number }
  | { kind: "here"; why: StartPlaceWhy };
export function chosenPlace(result: unknown): ChosenPlace | undefined;
