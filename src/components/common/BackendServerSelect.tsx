import { useId } from "react";
import { FormField } from "@/components/common/FormField";
import {
	Select,
	SelectContent,
	SelectItem,
	SelectTrigger,
	SelectValue,
} from "@/components/ui/select";
import { t } from "@/lib/i18n";
import type { DureBackendProfileChoice } from "@/lib/ipc/dureBackendProfiles";

export function BackendServerSelect({
	profiles,
	value,
	onChange,
	label,
	disabled,
	labelOf,
}: {
	profiles: DureBackendProfileChoice[];
	value?: string;
	onChange: (id: string) => void;
	label: string;
	disabled?: boolean;
	labelOf?: (profile: DureBackendProfileChoice) => string;
}) {
	const id = useId();
	return (
		<FormField label={label} htmlFor={id}>
			<Select value={value ?? ""} onValueChange={onChange} disabled={disabled}>
				<SelectTrigger id={id}>
					<SelectValue placeholder={label} />
				</SelectTrigger>
				<SelectContent>
					{profiles.map((profile) => (
						<SelectItem key={profile.id} value={profile.id}>
							{labelOf
								? labelOf(profile)
								: profile.kind === "local"
									? t("common.backend.thisComputer")
									: profile.id}
						</SelectItem>
					))}
				</SelectContent>
			</Select>
		</FormField>
	);
}
