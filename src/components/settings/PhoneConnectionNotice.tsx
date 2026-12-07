/**
 * Settings → Mobile when phones cannot connect (#1246, design v2 4.6).
 *
 * One sentence and one action per cause, in the page's warn Alert layout (the
 * same card as a failed device removal). The causes, their copy and which of
 * them replace the page are data in `HUB_NOTICES`; this component only draws
 * one and runs its action. What follows the action arrives as a new host
 * state, so the notice has no state of its own beyond the press.
 */

import { useState } from "react";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { ErrorText } from "@/components/ui/error-text";
import { HUB_NOTICE_ACTION, type HubHostNotice } from "@/lib/hub/hostState";
import { t } from "@/lib/i18n";
import { hubHostAct } from "@/lib/ipc";
import { HUB_NOTICES } from "@/lib/settings/mobilePairing";

export function PhoneConnectionNotice({ notice }: { notice: HubHostNotice }) {
	const copy = HUB_NOTICES[notice.cause];
	const [confirming, setConfirming] = useState(false);
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState<string | undefined>();

	const act = async () => {
		setBusy(true);
		setError(undefined);
		try {
			await hubHostAct(HUB_NOTICE_ACTION[notice.cause]);
			setConfirming(false);
		} catch (cause) {
			setError(String(cause));
		} finally {
			setBusy(false);
		}
	};

	return (
		<>
			<Alert
				icon={false}
				tone="warn"
				role="alert"
				className="grid gap-2 text-sm"
			>
				<p className="font-medium">
					{t(
						copy.sentence,
						"reason" in notice ? { reason: notice.reason } : undefined,
					)}
				</p>
				{error && !confirming && <ErrorText>{error}</ErrorText>}
				<div className="flex flex-wrap gap-2">
					<Button
						type="button"
						variant="outline"
						size="sm"
						disabled={busy}
						onClick={() => (copy.confirm ? setConfirming(true) : void act())}
					>
						{t(copy.action)}
					</Button>
				</div>
			</Alert>
			{copy.confirm && (
				<Dialog
					open={confirming}
					onOpenChange={(open) => {
						if (!open && !busy) setConfirming(false);
					}}
				>
					<DialogContent showCloseButton={false}>
						<DialogHeader>
							<DialogTitle>{t(copy.confirm.title)}</DialogTitle>
							<DialogDescription>
								{t(copy.confirm.description)}
							</DialogDescription>
						</DialogHeader>
						{error && <ErrorText>{error}</ErrorText>}
						<DialogActionFooter
							onCancel={() => setConfirming(false)}
							confirmLabel={t(copy.action)}
							busy={busy}
							variant={copy.confirm.destructive ? "destructive" : "default"}
							onConfirm={() => void act()}
						/>
					</DialogContent>
				</Dialog>
			)}
		</>
	);
}
