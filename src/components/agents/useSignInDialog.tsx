import type { ReactNode } from "react";
import {
	Dialog,
	DialogContent,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { useWorkSignIn, type WorkSignIn } from "@/components/work/useWorkSignIn";
import { SignInTerminal } from "@/components/work/WorkSignInPanel";

/** Runs a provider's own sign-in, account removal or installer over the page
 * that asks for it (#4173), such as Settings, which stays as it was. The
 * terminal closes once its command succeeds; one that failed stays to be read,
 * and closing it ends the command. The surface renders `dialog`, which
 * outlives the menu or row that opened it. */
export function useSignInDialog(): {
	readonly open: WorkSignIn["open"];
	readonly dialog: ReactNode;
} {
	const { panel, open, exited, close } = useWorkSignIn(() => {});
	return {
		open,
		dialog: panel && (
			<Dialog open onOpenChange={(next) => !next && close()}>
				{/* Escape is the terminal's, and a click beside it would end the
				    command. */}
				<DialogContent
					dismiss="none"
					aria-describedby={undefined}
					className="sm:max-w-2xl"
				>
					<DialogHeader>
						<DialogTitle className="pr-6 leading-snug">{panel.label}</DialogTitle>
					</DialogHeader>
					<div className="flex h-[min(24rem,60vh)] flex-col overflow-hidden rounded-md">
						<SignInTerminal shell={panel.shell} exited={exited} />
					</div>
				</DialogContent>
			</Dialog>
		),
	};
}
