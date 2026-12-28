import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import {
	Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle,
} from "@/components/ui/dialog";
import { t } from "@/lib/i18n";
import type { ProjectsStoreSlice } from "@/lib/spaces/projectsStoreSlice";

export function SharedProjectQuestion({ path, answer }: NonNullable<ProjectsStoreSlice["sharedProjectQuestion"]>) {
	return (
		<Dialog open onOpenChange={(open) => { if (!open) answer(false); }}>
			<DialogContent showCloseButton={false}>
				<DialogHeader>
					<DialogTitle>{t("ipc.dureBackend.sharedProjectWarning")}</DialogTitle>
					<DialogDescription className="wrap-anywhere" dir="auto">{path}</DialogDescription>
				</DialogHeader>
				<DialogActionFooter
					cancelLabel={t("ipc.dureBackend.sharedProjectChoose")}
					onCancel={() => answer(false)}
					confirmLabel={t("ipc.dureBackend.sharedProjectUse")}
					onConfirm={() => answer(true)}
				/>
			</DialogContent>
		</Dialog>
	);
}
