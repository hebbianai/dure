import { t } from "@/lib/i18n";

/** Someone's name in a row. Until it is known, a short bar holds its place:
 * never their id, which nobody can read. */
export function TeamName({ name }: { name: string | undefined }) {
	if (name !== undefined) return name;
	return (
		<span data-slot="team-name-unknown">
			<span className="sr-only">{t("team.someone")}</span>
			<span
				aria-hidden="true"
				className="inline-block h-[0.7em] w-16 max-w-full rounded-full bg-glass-tint-selected align-baseline"
			/>
		</span>
	);
}
