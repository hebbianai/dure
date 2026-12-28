import { CornerNotice } from "@/components/common/CornerNotice";
import { FLOATING_CARD } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import type { SignInExpiryNoticeBundle } from "@/lib/usage/signInExpiryNotice";
import type { SignInExpiryNoticeState } from "@/lib/usage/useSignInExpiryNotice";
import { accountSignInExpiryDay } from "@/lib/usage/usageLabels";
import { PROVIDERS } from "@/types";

function SignInExpiryNoticeCard({
	bundle,
	onSignIn,
	onDismiss,
}: {
	bundle: SignInExpiryNoticeBundle;
	onSignIn: () => void;
	onDismiss: () => void;
}) {
	const count = bundle.entries.length;
	const provider = PROVIDERS[bundle.primary.provider].label;
	const title =
		count === 1
			? t("agents.signInExpiryNotice.titleOne", { provider })
			: t("agents.signInExpiryNotice.titleMany", { count, provider });
	const body =
		count === 1
			? t("agents.signInExpiryNotice.bodyOne")
			: t("agents.signInExpiryNotice.bodyMany");
	return (
		<CornerNotice live="polite">
			<section
				aria-labelledby="sign-in-expiry-notice-title"
				data-slot="sign-in-expiry-notice"
				className={`pointer-events-auto p-4 text-foreground ${FLOATING_CARD}`}
			>
				<h2 id="sign-in-expiry-notice-title" className="text-base font-semibold">
					{title}
				</h2>
				<p className="mt-2 text-sm text-muted-foreground">{body}</p>
				<ul className="mt-3 flex max-h-40 flex-col gap-1.5 overflow-y-auto text-xs">
					{bundle.entries.map((entry) => {
						const label = entry.serverName
							? t("agents.signInExpiryNotice.onServer", {
									account: entry.accountName,
									server: entry.serverName,
								})
							: entry.accountName;
						const expiry = accountSignInExpiryDay(entry.loginExpiresAtMs);
						return (
							<li
								key={entry.key}
								className="flex flex-wrap items-baseline justify-between gap-x-2 gap-y-0.5"
							>
								<span className="font-medium text-foreground [overflow-wrap:anywhere]">
									{label}
								</span>
								{expiry && (
									<span
										className={
											expiry.isToday
												? "shrink-0 text-status-warn"
												: "shrink-0 text-muted-foreground"
										}
									>
										{expiry.label}
									</span>
								)}
							</li>
						);
					})}
				</ul>
				<div className="mt-4 flex flex-wrap items-center gap-2">
					<Button type="button" size="sm" onClick={onSignIn}>
						{t("agents.signIn.again")}
					</Button>
					<Button type="button" size="sm" variant="outline" onClick={onDismiss}>
						{t("common.close")}
					</Button>
				</div>
			</section>
		</CornerNotice>
	);
}

export function SignInExpiryNotice({
	notice,
	hidden = false,
}: {
	notice: SignInExpiryNoticeState | null;
	hidden?: boolean;
}) {
	if (hidden || !notice) return null;
	return (
		<SignInExpiryNoticeCard
			bundle={notice.bundle}
			onSignIn={notice.signIn}
			onDismiss={notice.dismiss}
		/>
	);
}
