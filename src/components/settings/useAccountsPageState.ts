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
  const presentations = useStore(s => s.agentRuntimeLaunchPresentation);
  return {
    agents: agents.filter(agent => presentedAgentDisplayState(display[agent.id], activity[agent.id]) !== "exited"),
    skip, presentations,
    accounts,
    activeAccounts,
    addAccount,
    setActiveAccount,
  };
}

// Only a successful listing is evidence that an account folder is missing.
export function useAccountFolders(accounts: ReturnType<typeof useAccountsPageState>["accounts"], local: boolean) {
  const [root, setRoot] = useState<string>();
  const [folders, setFolders] = useState<Set<string>>();
  useEffect(() => {
    if (local && !root) void appHomeInfo().then(home => setRoot(`${home.appRoot}/accounts`)).catch(() => {});
  }, [local, root]);
  useEffect(() => {
    if (!root || !local) return;
    let current = true;
    void listDir(root, true).then(entries => {
      if (current) setFolders(new Set(entries.filter(entry => entry.isDir).map(entry => entry.name)));
    }).catch(() => { if (current) setFolders(undefined); });
    return () => { current = false; };
  }, [accounts, local, root]);
  return {root, folders};
}
