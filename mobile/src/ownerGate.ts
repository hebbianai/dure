/**
 * The owner's sheet before an answer leaves this phone: an approval's, by
 * the person's setting, or a server key's accept, every time (#1787).
 */

import { type ApprovalGate, createApprovalGate } from "./approvalGate";
import { type BiometricBridge, confirmOwner } from "./biometricLock";
import { t } from "./i18n";

export interface OwnerGatePort {
	/** Read on every admit: the setting can change while a session is open. */
	enabled(): boolean;
	bridge(): Promise<BiometricBridge>;
	/** Says why an answer did not leave. */
	say(banner: string): void;
	/**
	 * Whether an answer leaves a phone with no passcode, which has nothing to
	 * check its owner with. The approval setting is on by default, so it must
	 * not hold such a phone out of its approvals (#3572). Left out, it refuses.
	 */
	readonly passWithoutPasscode?: boolean;
	/** The sheet's reason, as a locale key. */
	readonly reason?: string;
	/** What to say where the phone can't check its owner, as a locale key. */
	readonly unavailable?: string;
	/** What to say when the owner cancelled the sheet, as a locale key. */
	readonly cancelled?: string;
	/** What to say when the sheet didn't pass, as a locale key. */
	readonly failed?: string;
}

/**
 * The sheet, as every surface that answers asks it. Named by outcome: a
 * sheet the system could not show, or a face it did not accept, is not
 * something the owner cancelled.
 */
export function ownerGate(port: OwnerGatePort): ApprovalGate {
	return createApprovalGate({
		enabled: () => port.enabled(),
		confirm: async () => {
			const check = await confirmOwner(
				await port.bridge(),
				t(port.reason ?? "approval.biometricRequired"),
			);
			return check === "no_passcode" && port.passWithoutPasscode ? "passed" : check;
		},
		refused: (check) =>
			port.say(
				check === "cancelled"
					? t(port.cancelled ?? "approval.biometricCancelled")
					: check === "unavailable" || check === "no_passcode"
						? t(port.unavailable ?? "approval.biometricUnavailable")
						: t(port.failed ?? "approval.biometricFailedToSend"),
			),
	});
}
