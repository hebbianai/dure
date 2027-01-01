import { useEffect, useState } from "react";
import { useCopyFeedback } from "@/components/common/useCopyFeedback";
import { QrPanel } from "@/components/settings/PairingCodePanel";
import { SentenceWithLink, Step, StepHeading } from "@/components/settings/PairingSteps";
import { Segmented } from "@/components/ui/segmented";
import { t } from "@/lib/i18n";
import { mobilePairingQr, type QrMatrix } from "@/lib/ipc";
import { MOBILE_INSTALL_URL, type MobilePlatform } from "@/lib/settings/mobilePairing";

/** The install QR links to the selected platform's store. */
export function InstallStep({ total }: { total: number }) {
	const [platform, setPlatform] = useState<MobilePlatform>("ios");
	const [matrix, setMatrix] = useState<QrMatrix | undefined>();
	const { status: copyStatus, copy } = useCopyFeedback({
		resetMs: 2000,
		write: (text) => navigator.clipboard.writeText(text),
	});
	const url = MOBILE_INSTALL_URL[platform];

	useEffect(() => {
		let alive = true;
		setMatrix(undefined);
		void (async () => {
			try {
				const grid = await mobilePairingQr(url);
				if (alive) setMatrix(grid);
			} catch {
				// QR을 못 그려도 링크 복사는 남는다. 이 자리에 오류 문장을 세우면
				// 실제로 할 수 있는 일(복사)이 경고 아래로 밀린다.
			}
		})();
		return () => {
			alive = false;
		};
	}, [url]);

	return (
		<>
			<StepHeading
				index={1}
				total={total}
				title={t("settings.mobile.install.heading")}
			/>
			<div className="flex flex-wrap items-start gap-10">
				<ol className="flex min-w-[min(100%,14rem)] flex-1 list-none flex-col gap-6">
					<Step index={1}>
						<p>{t("settings.mobile.install.step1")}</p>
						<div className="flex flex-col gap-2">
							<Segmented<MobilePlatform>
								variant="pills"
								// 시안의 트랙은 136px — 두 라벨만큼이다. 폭을 내용에 맞추지
								// 않으면 flex 열의 stretch가 트랙을 단계 폭까지 늘린다.
								className="w-fit"
								value={platform}
								onChange={setPlatform}
								options={[
									{ value: "ios", label: "iOS" },
									{ value: "android", label: "Android" },
								]}
							/>
							<SentenceWithLink
								sentence={t("settings.mobile.install.orSend")}
								link={
									copyStatus === "copied"
										? t("settings.mobilePairing.copied")
										: t("settings.mobile.install.copyLink")
								}
								onClick={() => void copy(url)}
							/>
						</div>
					</Step>
					<Step index={2}>
						<p>{t("settings.mobile.install.step2")}</p>
					</Step>
				</ol>
				<QrPanel matrix={matrix} label={t("settings.mobile.install.qrAlt")} />
			</div>
		</>
	);
}
