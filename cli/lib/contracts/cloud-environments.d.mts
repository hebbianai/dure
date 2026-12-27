export const CLOUD_ENVIRONMENTS: string;
export interface CloudChoices {
  recent: { id: string; project: string; at: number }[];
  catalog?: { id: string; name: string; shared?: boolean }[];
  lastUsed?: string;
}
export function cloudChoices(provider: string, result: unknown): CloudChoices;
export function validEnvironmentName(value: unknown): boolean;
