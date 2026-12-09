import type { CommandError } from "./ipc";

/** The stable code a failure carries, whatever else it says. */
export function errorCode(value: unknown): string | undefined {
  return typeof value === "object" && value !== null
    && "code" in value && typeof value.code === "string" ? value.code : undefined;
}

export function isCommandError(value: unknown): value is CommandError {
  return errorCode(value) !== undefined
    && typeof (value as { message?: unknown }).message === "string";
}

export function describeError(error: unknown): string {
  return isCommandError(error) ? `${error.message} (${error.code})` : String(error);
}
