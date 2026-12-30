import type { Provider } from "./provider-catalog.mjs";

export function isProviderModelSelection(value: unknown): value is string;
export function isProviderEffortSelection(value: unknown): value is string;

export declare function validAutomaticSelection(provider: unknown, profile: unknown, model: unknown, requested?: string): provider is Provider;
