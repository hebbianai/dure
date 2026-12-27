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

/** Only the phone's own words belong on a terminal that could not open. */
export function hubTerminalFailure(error: unknown): string | undefined {
  if (!isCommandError(error)) return undefined;
  if (error.code === "hub_attach_failed") {
    const key = `terminal.attach.${error.message}`;
    return t(key in en ? key : "terminal.connectionLost");
  }
  if (error.code === "hmux_unexpected_frame" || error.code.startsWith("hmux_transport_")) {
    return t("terminal.connectionLost");
  }
  return undefined;
}
