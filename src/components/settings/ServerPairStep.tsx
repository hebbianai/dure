import { ArrowRight } from "lucide-react";
import { useCallback, useMemo } from "react";
import { KeepWhole } from "@/components/common/KeepWhole";
import { PairingCodePanel } from "@/components/settings/PairingCodePanel";
import { Step } from "@/components/settings/PairingSteps";
import { MobileNotice } from "@/components/settings/PhoneConnectionNotice";
import { usePairingCodeState } from "@/components/settings/usePairingCodeState";
import { type OneTimeCodes, useOneTimeCode } from "@/components/settings/useOneTimeCode";
import { Button } from "@/components/ui/button";
import { hostAlertChoices } from "@/lib/hub/hostAlertChoices";
import { t } from "@/lib/i18n";
import type { PairedDevice } from "@/lib/ipc";
import {
	hubHostCodeWithdraw,
	hubHostPairingOffer,
	hubHostPhoneRemove,
} from "@/lib/ipc/hostPhones";
import {
	type PhoneServer,
	pairingRefusalLine,
	refusalDetails,
	SERVER_PHONES_SINCE,
} from "@/lib/settings/serverPhones";
import { cn } from "@/lib/utils";

/** Pairing a phone with one server: the code the server drew, and what became
 *  of it. `onClose` goes back to the list, and `onLeft` follows once the code is
 *  settled, when the server may have a phone more. */
export function ServerPairStep({
	server: { profileId, name },
	readDevices: devicesOf,
	onClose,
	onLeft,
}: {
	server: PhoneServer;
	/** Read a server's phones, where the list keeps them too. */
	readDevices: (profileId: string) => Promise<PairedDevice[]>;
	onClose: () => void;
	onLeft: (profileId: string) => void;
}) {
	const codes = useMemo<OneTimeCodes>(
		() => ({
			draw: () =>
				hubHostPairingOffer(
					profileId,
					t("settings.hubRelay.defaultDeviceName"),
					name,
					hostAlertChoices(profileId),
				),
			withdraw: (deviceId) => hubHostCodeWithdraw(profileId, deviceId),
			remove: (deviceId) => hubHostPhoneRemove(profileId, deviceId),
			left: () => onLeft(profileId),
		}),
		[profileId, name, onLeft],
	);
	const { code, failure, drawNew, removePhone } = useOneTimeCode(codes);
	const readDevices = useCallback(() => devicesOf(profileId), [devicesOf, profileId]);
	const state = usePairingCodeState(code, readDevices);
	const taken = state.kind === "taken" || state.kind === "used" || state.kind === "paired";
	return (
		<>
			<div className="flex flex-col gap-2.5 pt-6">
				<h3 className="text-xl leading-[26px] font-semibold text-foreground">
					<KeepWhole text={t("settings.mobile.servers.pair.heading", { name })} name={name} />
				</h3>
				<p className="text-sm text-muted-foreground">
					<KeepWhole text={t("settings.mobile.servers.pair.desc", { name })} name={name} />
				</p>
			</div>
			{failure !== undefined && (
				<div className="pt-4">
					<MobileNotice
						sentence={
							failure.action === "remove" && (state.kind === "used" || state.kind === "paired")
								? t("settings.mobile.servers.removeFailed", {
										phone: state.device.label,
										name,
									})
								: t(pairingRefusalLine(failure.cause), { name })
						}
						details={refusalDetails(failure.cause)}
						action={{
							label: t("common.retry"),
							run: failure.action === "remove" ? removePhone : drawNew,
						}}
					/>
				</div>
			)}
			{(failure === undefined || code !== undefined) && (
				<div className="flex flex-wrap items-start gap-10 pt-4">
					<ol
						className={cn(
							"flex min-w-[min(100%,18rem)] flex-1 list-none flex-col gap-6",
							taken && "opacity-50",
						)}
					>
						<Step index={1}>
							<p>{t("settings.mobile.pair.step1")}</p>
							{!taken && SERVER_PHONES_SINCE !== undefined && (
								<p className="text-xs text-muted-foreground">
									{t("settings.mobile.servers.pair.needsVersion", {
										version: SERVER_PHONES_SINCE,
									})}
								</p>
							)}
						</Step>
						<Step index={2}>
							<p className="flex flex-wrap items-center gap-1.5">
								<span className="rounded-md border border-border bg-muted px-2 py-0.5 text-xs font-medium text-foreground">
									{t("settings.mobile.pair.scanButton")}
								</span>
								{t("settings.mobile.pair.step2")}
							</p>
						</Step>
						<Step index={3}>
							<p>{t("settings.mobile.servers.pair.scan")}</p>
							{code && state.kind === "open" && (
								<p className="text-xs text-muted-foreground">
									{t("settings.mobile.pair.oneTime", {
										minutes: code.lifetimeMinutes,
									})}
								</p>
							)}
						</Step>
					</ol>
					<PairingCodePanel
						code={code}
						state={state}
						onNew={() => void drawNew()}
						onRemove={() => void removePhone()}
					/>
				</div>
			)}
			<div className="mt-auto flex justify-between pt-8">
				{/* A phone has used the code, so there is nothing to go back to. */}
				{taken ? (
					<span />
				) : (
					<Button variant="ghost" size="lg" onClick={onClose}>
						<ArrowRight data-icon="inline-start" className="rotate-180" />
						{t("common.back")}
					</Button>
				)}
				<Button size="lg" disabled={!taken} onClick={onClose}>
					{t("common.done")}
				</Button>
			</div>
		</>
	);
}
