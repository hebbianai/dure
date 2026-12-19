import { type Dispatch, type SetStateAction, useRef, useState } from "react";
import { Input } from "@/components/ui/input";
import { accountNameRefusal, renameAccount } from "@/lib/agents/accountRename";
import type { AccountProfile, Provider } from "@/types";

type ProviderError = { provider: Provider; message: string } | null;

/**
 * The in-place rename of one account row on the Accounts page. This
 * computer's backend keeps the name (#2659): a refused or unsaved name keeps
 * the old one and says why under the provider, and a kept one clears that
 * provider's message. Enter, leaving the field and Escape each end it once.
 */
export function AccountNameEditor({
	account,
	onClose,
	setError,
}: {
	account: AccountProfile;
	onClose: () => void;
	setError: Dispatch<SetStateAction<ProviderError>>;
}) {
	const [draft, setDraft] = useState(account.name);
	const ended = useRef(false);
	const end = (save: boolean) => {
		if (ended.current) return;
		ended.current = true;
		onClose();
		const name = draft.trim();
		if (!save || !name) return;
		const { provider } = account;
		void renameAccount(account.id, name).then((outcome) =>
			setError((current) =>
				outcome !== "renamed"
					? { provider, message: accountNameRefusal(provider, name, outcome) }
					: current?.provider === provider
						? null
						: current,
			),
		);
	};
	return (
		<Input
			autoFocus
			value={draft}
			onChange={(e) => setDraft(e.target.value)}
			onClick={(e) => e.stopPropagation()}
			onBlur={() => end(true)}
			onKeyDown={(e) => {
				if (e.key === "Enter") end(true);
				if (e.key === "Escape") {
					// Escape would otherwise close the settings dialog itself.
					e.stopPropagation();
					end(false);
				}
			}}
			className="h-5 rounded-md px-1.5 py-0 text-sm"
		/>
	);
}
