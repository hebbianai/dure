import { Button } from "@/components/ui/button";
import { DureLoader } from "@/components/ui/dure-loader";
import { t } from "@/lib/i18n";
import { openSettingsPage } from "@/lib/settings/settingsBus";

/** Starts this app's own backend in place of the older one, and, when an
 * older one hung in its way, leads to where that is settled. */
export function StartCurrentBackend({
	app,
	starting,
	inTheWay,
	onStart,
}: {
	/** This app's own release. */
	app: string;
	starting: boolean;
	/** An older backend hung in its way. */
	inTheWay: boolean;
	onStart: () => void;
}) {
	if (inTheWay && !starting)
		return (
			<Button
				type="button"
				size="xs"
				onClick={() => openSettingsPage("backends")}
			>
				{t("agents.nativeChat.error.showBackends")}
			</Button>
		);
	return (
		<Button
			type="button"
			size="xs"
			className="aria-busy:pointer-events-none"
			aria-busy={starting}
			onClick={onStart}
		>
			{starting && <DureLoader decorative />}
			{t(
				starting
					? "agents.nativeChat.error.startingCurrent"
					: "agents.nativeChat.error.startCurrent",
				{ app },
			)}
		</Button>
	);
}
