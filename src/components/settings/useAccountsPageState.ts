// AccountsPage's designated store-wiring point (cluster wiring hook). Every
// global-store subscription the provider-accounts page needs lives here; the
// component consumes the returned values and keeps rendering only. Each
// selector stays its own useStore subscription so rerender semantics match
// the previous inline wiring exactly.
import { useStore } from "@/store";

export function useAccountsPageState() {
  const accounts = useStore((s) => s.accounts);
  const activeAccounts = useStore((s) => s.activeAccounts);
  const addAccount = useStore((s) => s.addAccount);
  const renameAccount = useStore((s) => s.renameAccount);
  const removeAccount = useStore((s) => s.removeAccount);
  const setActiveAccount = useStore((s) => s.setActiveAccount);
  return {
    accounts,
    activeAccounts,
    addAccount,
    renameAccount,
    removeAccount,
    setActiveAccount,
  };
}
