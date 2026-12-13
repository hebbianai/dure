import { useEffect, useState } from "react";
import { SshRefusalNotice } from "@/components/ssh/SshRefusalNotice";
import { Dialog, DialogContent, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { type SshRefusalSteps, sshRefusalSteps } from "@/lib/ssh/sshRefusalSteps";

/** The whole notice for a refused Host that a toast reported, over whatever is
 *  on screen. Each window root mounts one, beside its toasts. */
export function SshRefusalStepsDialog() {
	const [shown, setShown] = useState<SshRefusalSteps | null>(null);
	useEffect(() => sshRefusalSteps.subscribe(setShown), []);
	if (!shown) return null;
	const close = () => setShown(null);
	return (
		<Dialog open onOpenChange={(open) => !open && close()}>
			<DialogContent aria-describedby={undefined}>
				<DialogHeader>
					<DialogTitle className="pr-6 leading-snug break-words">{shown.refusal.message}</DialogTitle>
				</DialogHeader>
				<SshRefusalNotice
					refusal={shown.refusal}
					titled
					leaveDialog={() => {
						close();
						shown.onLeave();
					}}
					className="max-w-none"
				/>
			</DialogContent>
		</Dialog>
	);
}
