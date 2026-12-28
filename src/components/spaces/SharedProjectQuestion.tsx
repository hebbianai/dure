import { useRef } from "react";
import { ConfirmationButton } from "@/components/ui/button";
import {
	Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle,
} from "@/components/ui/dialog";
import { t } from "@/lib/i18n";
import type { ProjectsStoreSlice } from "@/lib/spaces/projectsStoreSlice";

/** The safe answer is the filled button and has the focus; Escape gives it too. */
export function SharedProjectQuestion({ path, answer }: NonNullable<ProjectsStoreSlice["sharedProjectQuestion"]>) {
	const another = useRef<HTMLButtonElement>(null);
	return (
		<Dialog open onOpenChange={(open) => { if (!open) answer(false); }}>
			<DialogContent
				showCloseButton={false}
				onOpenAutoFocus={(event) => {
					event.preventDefault();
					another.current?.focus();
				}}
			>
				<DialogHeader>
					<DialogTitle>{t("ipc.dureBackend.sharedProjectWarning")}</DialogTitle>
					<DialogDescription className="wrap-anywhere" dir="auto">{path}</DialogDescription>
				</DialogHeader>
				<DialogFooter>
					<ConfirmationButton variant="glass" onClick={() => answer(true)}>
						{t("ipc.dureBackend.sharedProjectUse")}
					</ConfirmationButton>
					<ConfirmationButton ref={another} onClick={() => answer(false)}>
						{t("ipc.dureBackend.sharedProjectChoose")}
					</ConfirmationButton>
				</DialogFooter>
			</DialogContent>
		</Dialog>
	);
}
