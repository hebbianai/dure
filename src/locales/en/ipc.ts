export const ipcEnglishTranslations: Record<string, string> = {
	"ipc.dureRun.antigravityFirstSetup":
		"Antigravity's first setup is still open for {account}. Start an agent on it without a task and answer its questions in its terminal, or start this one as a Chat. Then try again.",
	"ipc.dureRun.antigravityUnchanged":
		"Nothing changed. Antigravity's first setup is still open for {account}. Start an agent on it without a task and answer its questions in its terminal. Then try again.",
	"ipc.dureRun.antigravitySchedule": "Antigravity's first setup is still open.",
	"ipc.dureRun.antigravitySetupInTerminal":
		"Antigravity's first setup is still open for {account}. Answer its questions in the agent's terminal. Do not send the task again.",
	"ipc.dureRun.providerNotFound":
		"This agent's CLI isn't installed where it would run, or isn't on PATH. Install it there, then try again.",
	"ipc.dureRun.providerNotExecutable":
		"The provider executable cannot run. Check its path and execute permissions on the execution host, then retry this request.",
	"ipc.dureRun.providerLookupFailed":
		"Dure could not inspect the provider executable on the execution host. Check path and access permissions, then retry this request.",
	"ipc.dureRun.providerPathMissing":
		"PATH is unavailable on the execution host. Restore PATH, then retry this request.",
	"ipc.browser.invalidResponse":
		"Browser state could not be read. Refresh the pane.",
	"ipc.browser.connectionChanged":
		"The browser connection changed. Reconnect to choose a browser.",
	"ipc.browser.unavailable":
		"This browser is no longer available. Reconnect to choose a browser.",
	"ipc.browser.developmentRequired": "Update the selected server to use Browser, then reconnect.",
	"ipc.browser.runtimeRequired": "Download the browser runtime to use Browser on this server.",
	"ipc.browser.requestFailed":
		"The browser request did not finish. Check its status before trying again.",
	"ipc.agentConversation.invalidResponse": "The agent conversation response is invalid.",
	"ipc.agentConversation.requestFailed": "The agent conversation request failed.",
	"ipc.agentRuntime.invalidResponse": "The agent runtime response is invalid.",
	"ipc.agentRuntime.requestFailed": "The agent runtime request failed.",
	"ipc.agentNotices.invalidResponse": "The response with agents' messages is invalid.",
	"ipc.agentNotices.requestFailed": "The request for agents' messages failed.",
	"ipc.agentConversation.deliveryUnconfirmed": "Message delivery could not be confirmed. Check the conversation before sending again.",
	"ipc.dureBackend.generationChanged": "The Dure backend generation has changed. Retry with the same request.",
	"ipc.dureBackend.operationNotListed": "This version of Dure can't do this. Update Dure and try again.",
	"ipc.dureBackend.stoppedOnTheWay": "Couldn't reach the backend through its jump hosts. Settings → {page} says why.",
	"ipc.dureBackend.sharedProjectAdvice": "To use a folder other accounts can change, choose it in Dure’s main window.",
	"ipc.dureBackend.sharedProjectAccount": "Other accounts can change this folder, and “{{account}}” can sign in to this computer. To use the folder, choose it in Dure’s main window.",
	"ipc.dureBackend.sharedProjectWarning": "Other accounts on this computer can change files in this folder.",
	"ipc.dureBackend.sharedProjectUse": "Use it anyway",
	"ipc.dureBackend.sharedProjectChoose": "Choose another folder",
	"ipc.dureBackend.projectRootWritableByOthers": "Other users can write to the project folder, so Dure will not run agents in it. Remove their write access with chmod go-w <project-folder>, then retry. Group write is accepted only when the folder's group is your private group.",
	"ipc.dureBackend.projectRootUnsafe": "The project folder must be a directory you own, named by its real path without symbolic links, that other users cannot write to. Fix the folder or choose another, then retry.",
	"ipc.dureCoordinator.bindingMismatch": "The coordinator binding response does not match the current pane.",
	"ipc.dureDelegation.invalidResponse": "The Dure backend returned an invalid delegation response.",
	"ipc.dureDelegation.receiptMismatch": "The Dure backend returned a delegation receipt that does not match the request.",
	"ipc.dureDelegation.requestFailed": "The Dure delegation request failed.",
	"ipc.dureDispatch.inspectionReceiptMismatch": "The Dure Dispatch inspection receipt does not match the exact Session.",
	"ipc.dureDispatch.rebindReceiptMismatch": "The Dure Dispatch rebind receipt does not match the journal-selected Sessions.",
	"ipc.dureOrchestration.apiResponseMismatch": "The Dure orchestration API response does not match the request.",
	"ipc.dureOrchestration.authorityGenerationChanged": "The Dure orchestration authority generation has changed; resynchronizing the Inbox.",
	"ipc.dureOrchestration.invalidResponse": "The Dure orchestration response format is invalid.",
	"ipc.dureOrchestration.receiptContractMismatch": "The Dure orchestration receipt does not match the contract.",
	"ipc.dureOrchestration.requestFailed": "The Dure orchestration request failed.",
	"ipc.dureOrchestration.responseMismatch": "The Dure orchestration response does not match the request.",
	"ipc.dureRun.invalidResponse": "The Dure backend returned an invalid Run response.",
	"ipc.dureRun.promptUncertain": "The agent started, but it never confirmed the prompt. Check its terminal before sending the request again.",
	"ipc.dureRun.receiptMismatch": "The Dure backend returned a Run receipt that does not match the request.",
	"ipc.dureRun.requestFailed": "The Dure backend Run request failed.",
	"ipc.browser.installationFailed": "Browser installation did not finish. Check the connection and try installing again.",
	"ipc.browser.platformUnavailable": "Browser is currently available only on Apple Silicon Macs.",
	"ipc.browser.profileNeedsRecovery": "This profile is waiting for its previous Browser to retire. Recover the profile to check ownership and keep your saved sign-ins.",
	"ipc.browser.profileRestartRequired": "Save your work and restart the computer running this server, then recover the profile again. Restarting only Dure is insufficient. Your saved sign-ins are preserved.",
	"ipc.browser.profileOwnerLive": "This profile still has an active owner or recovery in progress. Close its Browser through the owning server, then try recovery again.",
	"ipc.browser.profileRecoveryUnconfirmed": "Dure could not verify the profile’s writers. Keep the profile intact and inspect the server diagnostics.",
};
