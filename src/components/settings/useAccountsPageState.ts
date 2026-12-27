import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { presentedAgentDisplayState } from "@/lib/agents/agentStateModel";
import { useEffect, useState } from "react";
import { appHomeInfo, listDir } from "@/lib/ipc";
import { useStore } from "@/store";

export function useSettingsAccounts() {
  return useStore((s) => s.accounts);
}

export function useAccountsPageState() {
  const accounts = useSettingsAccounts();
  const activeAccounts = useStore((s) => s.activeAccounts);
  const addAccount = useStore((s) => s.addAccount);
  const setActiveAccount = useStore((s) => s.setActiveAccount);
  const agents = useStore(s => s.agents);
  const activity = useStore(s => s.agentActivity);
  const display = useAgentAttention(s => s.displayStates);
  const skip = useStore(s => s.skipPermissions);
  const forget = useStore(s => s.accountsToForget);
  const register = useStore(s => s.addRegisteredLogins);
  return {
    agents: agents.filter(agent => presentedAgentDisplayState(display[agent.id], activity[agent.id]) !== "exited"),
    skip, register, forget,
    accounts,
    activeAccounts,
    addAccount,
    setActiveAccount,
  };
}

// Only a successful listing is evidence that an account folder is missing.
export function useAccountFolders(accounts: ReturnType<typeof useAccountsPageState>["accounts"]) {
  const [root, setRoot] = useState<string>();
  const [folders, setFolders] = useState<Set<string>>();
  useEffect(() => {
    let current = true;
    void appHomeInfo().then(home => {
      const path = `${home.appRoot}/accounts`;
      if (current) setRoot(path);
      return listDir(path, true);
    }).then(entries => {
      if (current) setFolders(new Set(entries.filter(entry => entry.isDir).map(entry => entry.name)));
    }).catch(() => { if (current) setFolders(undefined); });
    return () => { current = false; };
  }, [accounts]);
  return {root, folders};
}
