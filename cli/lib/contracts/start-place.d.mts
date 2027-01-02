export const CHOOSE_PLACE: string;
export const PRIVATE_TASK: string;
export function privateFinding(finding: { kind?: string; line?: number }, index?: number): string | undefined;
type PrivateKind = "home_path" | "email" | "login" | "private_host" | "key";
export const PRIVATE_KINDS: PrivateKind[];
export function privateFindings(value: unknown): { kind: PrivateKind; line: number }[];
export const CLOUD_CHOICE: string;
/** Why a task stays on the computer; the other fields belong to one reason each. */
export interface StartPlaceWhy {
  reason: string;
  kind?: string;
  line?: number;
  files?: number;
  commits?: number;
  /** The commit of the folder the start was asked from, where that keeps it here. */
  baseCommitSha?: string;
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
  | { kind: "cloud"; environmentId?: string; executionProfile?: unknown; leftPercent?: number; resetsAtMs?: number; setFor?: string; refused?: RefusedStart; unsent?: { files: number; commits: number } }
  | { kind: "here"; why: StartPlaceWhy };
export function chosenPlace(result: unknown): ChosenPlace | undefined;
export const UNSAID: ReadonlySet<string>;
export function refusedStart(destination: unknown): RefusedStart | undefined;
export function hereKey(idempotencyKey: string): string;
