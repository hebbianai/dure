import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import { t } from "@/lib/i18n";

export function AppSignInHost({ host, signInHost, busy, onCancel, onConfirm }: {
	host: string;
	signInHost: string;
	busy: boolean;
	onCancel: () => void;
	onConfirm: () => void;
}) {
	return (
		<InlineConfirmRow wholeQuestion busy={busy}
			question={t("settings.custom.signInHost", { host, signInHost })}
			confirmVariant="default" confirmLabel={t("settings.custom.continue")}
			onCancel={onCancel} onConfirm={onConfirm} />
	);
}
