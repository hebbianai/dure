import { t } from "./i18n";
import { en } from "./locales/en";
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

/** Only a known gateway failure rules out watching as well as writing. */
export function hubTerminalFailure(error: unknown): {
  detail: string;
  sameForObserver: boolean;
  diagnostic?: string;
} | undefined {
  if (!isCommandError(error)) return undefined;
  if (error.code === "hub_attach_failed") {
    const key = `terminal.attach.${error.message}`;
    const known = key in en;
    return { detail: t(known ? key : "terminal.connectionLost"), sameForObserver: known };
  }
  // The command drops the Rust error variant. A closed transport or an
  // unexpected frame can be a peer's answer, so preserve its diagnostic.
  if (error.code === "hmux_transport_interrupted") {
    return { detail: t("terminal.connectionLost"), sameForObserver: false, diagnostic: describeError(error) };
  }
  return undefined;
}
