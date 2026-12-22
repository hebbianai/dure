/**
 * Face ID / fingerprint, for one purpose: proving the person holding the phone
 * is its owner before an approval is answered, and before that gate is armed
 * or disarmed.
 *
 * Same shape as `scanner.ts`: the plugin is behind an injectable bridge, and
 * every outcome is a value rather than an exception, so the screen can tell a
 * dismissed sheet from a missing plugin from a refused face.
 */

/** The plugin surface, injectable so tests and the desktop shell can stand in for it. */
export interface BiometricBridge {
  checkStatus(): Promise<{ isAvailable: boolean; biometryType: number; errorCode?: string }>;
  authenticate(
    reason: string,
    options?: { allowDeviceCredential?: boolean; cancelTitle?: string; title?: string },
  ): Promise<void>;
}

/**
 * What the device can check its owner with. `passcode` is a phone with no
 * usable sensor, where the sheet asks for the passcode instead. `unavailable`
 * has nothing to ask with; the desktop shell and jsdom answer it too.
 */
export type BiometryKind = "face" | "touch" | "passcode" | "unavailable";

/**
 * What one prompt came back with. `no_passcode` is a phone that has nothing
 * to check its owner with: iOS and Android enrol a face or a finger only
 * behind a passcode. `unavailable` is a sheet that could not be asked at all.
 */
export type BiometricCheck = "passed" | "cancelled" | "no_passcode" | "unavailable" | "failed";

/** The plugin's error code, on both platforms, for a phone with no passcode. */
const NO_PASSCODE = "passcodeNotSet";

/** The plugin's `BiometryType`: 0 none, 1 Touch ID, 2 Face ID, 3 iris. */
const FACE_ID = 2;
const TOUCH_LIKE = new Set([1, 3]);

/**
 * Asks the device what it can check its owner with. A phone without a usable
 * sensor still has its passcode, unless it says it has none; Android can say
 * so only when the sheet is asked (`confirmOwner`). A throw is
 * `unavailable`: the plugin exists only on Android and iOS, and a missing
 * command is the ordinary answer everywhere else.
 */
export async function probeBiometry(bridge: BiometricBridge): Promise<BiometryKind> {
  try {
    const status = await bridge.checkStatus();
    if (status.errorCode === NO_PASSCODE) return "unavailable";
    if (status.isAvailable && status.biometryType === FACE_ID) return "face";
    return status.isAvailable && TOUCH_LIKE.has(status.biometryType) ? "touch" : "passcode";
  } catch {
    return "unavailable";
  }
}

/**
 * Shows the system sheet and says how it ended.
 *
 * The passcode is allowed as a fallback: after enough failed faces the
 * sensor locks itself out, and without the passcode the gate would hold the
 * owner out of their own approvals until the phone is unlocked some other way.
 */
export async function confirmOwner(
  bridge: BiometricBridge,
  reason: string,
): Promise<BiometricCheck> {
  try {
    await bridge.authenticate(reason, { allowDeviceCredential: true });
    return "passed";
  } catch (error) {
    const text = describe(error);
    if (text.includes(NO_PASSCODE)) return "no_passcode";
    if (/cancel/i.test(text)) return "cancelled";
    if (/not found|unavailable|not available/i.test(text)) return "unavailable";
    return "failed";
  }
}

function describe(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  if (error && typeof error === "object") {
    const record = error as Record<string, unknown>;
    return [record.code, record.message]
      .filter((part) => typeof part === "string")
      .join(" ");
  }
  return String(error);
}
