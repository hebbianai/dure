import { Smartphone } from "lucide-react";
import { useId, useState } from "react";
import { KeepWhole } from "@/components/common/KeepWhole";
import { useHeldAnswers } from "@/components/common/useHeldAnswers";
import { useClockValue } from "@/components/spaces/useNowTick";
import { FLOATING_CARD } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import { hubHostPhoneAnswers } from "@/lib/ipc/hostPhones";
import { hubPhoneAnswers } from "@/lib/ipc/system";
import { answerRefusal } from "@/lib/settings/serverPhones";
import type { PhoneToAllow } from "@/lib/settings/settingsBus";
import { showErrorToast } from "@/lib/toast";
import { formatRelativeAge } from "@/lib/ui/relativeAge";

/** The corner card that asks whether a paired phone may answer for the person.
 *  It never takes the focus, and Don't allow comes before Allow, so a key
 *  pressed for something else can't allow a phone; nor can a press that began
 *  while the card was new. Mount it anew for each phone. */
function PhoneAnswersCard({
	phone,
	more,
	onAnswered,
	onFailed,
}: {
	phone: PhoneToAllow;
	/** How many other phones wait. */
	more: number;
	onAnswered: (phone: PhoneToAllow) => Promise<void>;
	/** The answer didn't get through: the phone may be gone. */
	onFailed: (phone: PhoneToAllow) => Promise<void>;
}) {
	const { server } = phone;
	const [busy, setBusy] = useState(false);
	const { answers, pressHandlers } = useHeldAnswers();
	const titleId = useId();
	const effectId = useId();
	const originId = useId();
	const pairedAt = phone.paired_at_ms;
	const age = useClockValue((nowMs) =>
		pairedAt === undefined ? "" : formatRelativeAge(pairedAt, nowMs),
	);
	const answer = async (allow: boolean) => {
		setBusy(true);
		try {
			await (server
				? hubHostPhoneAnswers(server.profileId, phone.device_id, allow)
				: hubPhoneAnswers(phone.device_id, allow));
			await onAnswered(phone);
		} catch (error) {
			showErrorToast(answerRefusal(error, server?.name));
			await onFailed(phone);
		} finally {
			setBusy(false);
		}
	};
	return (
		<section
			aria-labelledby={titleId}
			aria-describedby={phone.drawn_here ? effectId : `${effectId} ${originId}`}
			data-slot="phone-answers"
			{...pressHandlers}
			className={`pointer-events-auto p-4 text-foreground ${FLOATING_CARD}`}
		>
			<div className="flex items-start gap-2.5">
				<Smartphone className="mt-1 size-4 shrink-0 text-muted-foreground" aria-hidden />
				<div className="min-w-0 flex-1">
					<h2 id={titleId} className="text-base font-semibold break-words">
						{server ? (
							<KeepWhole
								text={t("settings.mobile.answers.titleOnServer", {
									phone: phone.label,
									server: server.name,
								})}
								name={server.name}
							/>
						) : (
							t("settings.mobile.answers.title", { phone: phone.label })
						)}
					</h2>
					<p className="text-meta text-muted-foreground">
						{age
							? t("settings.mobile.devices.paired", { age })
							: t("settings.mobile.answers.pairedBefore")}
						{phone.drawn_here && ` · ${t("settings.mobile.answers.drawnHere")}`}
					</p>
				</div>
			</div>
			<p id={effectId} className="mt-3 text-sm text-muted-foreground">
				{t("settings.mobile.answers.effect")}
			</p>
			{!phone.drawn_here && (
				<p id={originId} className="mt-2 text-sm text-status-warn">
					{t(age ? "settings.mobile.answers.elsewhere" : "settings.mobile.answers.unknownOrigin")}
				</p>
			)}
			<div className="mt-4 flex items-center justify-end gap-2">
				{more > 0 && (
					<p className="mr-auto text-meta text-muted-foreground">
						{t("settings.mobile.answers.more", { count: more })}
					</p>
				)}
				<Button
					type="button"
					size="sm"
					variant="outline"
					disabled={busy}
					onClick={(click) => {
						if (answers(click)) void answer(false);
					}}
				>
					{t("settings.mobile.answers.decline")}
				</Button>
				<Button
					type="button"
					size="sm"
					disabled={busy}
					onClick={(click) => {
						if (answers(click)) void answer(true);
					}}
				>
					{t("settings.mobile.answers.allow")}
				</Button>
			</div>
		</section>
	);
}

/** The corner's card for the first phone that waits, one at a time. `hidden`
 *  keeps the corner for a modal or a card that outranks it. */
export function PhoneAnswersCorner({
	waiting,
	hidden,
	onAnswered,
	onFailed,
}: {
	waiting: readonly PhoneToAllow[];
	hidden: boolean;
	onAnswered: (phone: PhoneToAllow) => Promise<void>;
	/** The answer didn't get through: the phone may be gone. */
	onFailed: (phone: PhoneToAllow) => Promise<void>;
}) {
	const first = waiting[0];
	if (hidden || !first) return null;
	return (
		<div className="fixed right-5 bottom-5 z-[100] w-[min(24rem,calc(100vw-2.5rem))]">
			<PhoneAnswersCard
				key={`${first.server?.profileId ?? ""} ${first.device_id}`}
				phone={first}
				more={waiting.length - 1}
				onAnswered={onAnswered}
				onFailed={onFailed}
			/>
		</div>
	);
}
