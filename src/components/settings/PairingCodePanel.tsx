import { Check, RotateCcw, Smartphone } from "lucide-react";
import type { ReactNode } from "react";
import { useCopyFeedback } from "@/components/common/useCopyFeedback";
import { QrImage } from "@/components/settings/QrImage";
import { useClockValue } from "@/components/spaces/useNowTick";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { t } from "@/lib/i18n";
import type { PairedDevice, QrMatrix } from "@/lib/ipc";
import type { PairingCodeState } from "@/lib/settings/mobilePairing";
import { formatRelativeAge } from "@/lib/ui/relativeAge";

/** The QR panel; both steps draw it in the same place at the same size. Its
 *  top edge stands where the first step's text starts (the 2px the text sits
 *  under its circle), so only that top offset is added — centred in a 272px
 *  box it began 26px below the text (owner call 2026-09-10). */
export function QrPanel({ matrix, label }: { matrix: QrMatrix | undefined; label: string }) {
	return (
		<div className="shrink-0 pt-0.5">
			{matrix ? (
				<QrImage matrix={matrix} label={label} />
			) : (
				<div className="grid size-[220px] place-items-center">
					<span className="text-xs text-muted-foreground">{t("settings.mobile.qr.building")}</span>
				</div>
			)}
		</div>
	);
}

/** Stands where the QR was, at its size. */
function InsteadOfQr({ children }: { children: ReactNode }) {
	return (
		<div className="shrink-0 pt-0.5">
			<div
				role="status"
				className="flex size-[220px] flex-col items-center justify-center gap-3 rounded-2xl border border-glass-hairline px-5 text-center"
			>
				{children}
			</div>
		</div>
	);
}

/** The phone that used the code. A name is the phone's own word, so the time
 *  is what tells the person whether it was theirs. */
function UsedBy({ device, connected }: { device: PairedDevice; connected: boolean }) {
	const atMs = device.redeemed?.at_ms;
	const age = useClockValue((nowMs) => (atMs === undefined ? "" : formatRelativeAge(atMs, nowMs)));
	const Icon = connected ? Check : Smartphone;
	return (
		<InsteadOfQr>
			<span className="grid size-10 place-items-center rounded-full bg-muted text-foreground">
				<Icon className="size-5" />
			</span>
			<div className="grid max-w-full gap-1">
				<p className="line-clamp-2 text-sm font-medium break-words text-foreground">
					{device.label}
				</p>
				{atMs !== undefined && (
					<p className="text-xs text-balance text-muted-foreground">
						{connected
							? t("settings.mobile.devices.paired", { age })
							: t("settings.mobile.pair.waiting", { age })}
					</p>
				)}
			</div>
		</InsteadOfQr>
	);
}

/** The right-hand side of the pairing step: the code, or what became of it. */
export function PairingCodePanel({
	code,
	state,
	onNew,
	onRemove,
}: {
	code: { matrix: QrMatrix; payload: string } | undefined;
	state: PairingCodeState;
	/** Draw another code. It never removes a phone that used this one. */
	onNew: () => void;
	/** Remove the phone that used this code. */
	onRemove: () => void;
}) {
	const { status: copyStatus, copy } = useCopyFeedback();
	if (code && (state.kind === "used" || state.kind === "paired")) {
		return (
			<div className="flex shrink-0 flex-col items-center gap-3">
				<UsedBy device={state.device} connected={state.kind === "paired"} />
				{/* Still waiting, the phone may be the person's own whose answer was
				    lost: the way out says what it does, not whose phone it is. */}
				<button
					type="button"
					onClick={onRemove}
					className="text-xs font-medium text-muted-foreground underline underline-offset-4"
				>
					{state.kind === "paired"
						? t("settings.mobile.pair.notYours")
						: t("settings.mobile.pair.removeAndRetry")}
				</button>
			</div>
		);
	}
	if (code && state.kind === "taken") {
		return (
			<InsteadOfQr>
				<p className="text-sm text-muted-foreground">{t("settings.mobile.pair.taken")}</p>
			</InsteadOfQr>
		);
	}
	if (code && state.kind === "expired") {
		return (
			<InsteadOfQr>
				<p className="text-sm text-muted-foreground">{t("settings.mobile.pair.expired")}</p>
				<Button variant="outline" size="sm" onClick={onNew}>
					<RotateCcw data-icon="inline-start" />
					{t("settings.mobile.pair.regenerate")}
				</Button>
			</InsteadOfQr>
		);
	}
	return (
		<div className="flex shrink-0 flex-col items-center gap-3">
			<QrPanel matrix={code?.matrix} label={t("settings.mobile.pair.qrAlt")} />
			<Button
				variant="outline"
				size="sm"
				disabled={!code}
				onClick={() => {
					if (code) void copy(code.payload);
				}}
			>
				{copyStatus === "copied"
					? t("settings.mobilePairing.copied")
					: t("settings.mobilePairing.copyCode")}
			</Button>
			{copyStatus === "failed" && <ErrorText>{t("common.copyToClipboardFailed")}</ErrorText>}
			<button
				type="button"
				onClick={onNew}
				className="flex items-center gap-1.5 text-xs text-muted-foreground"
			>
				<RotateCcw className="size-3.5" />
				{t("settings.mobile.pair.regenerate")}
			</button>
		</div>
	);
}
