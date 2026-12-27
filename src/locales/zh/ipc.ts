export const ipc: Record<string, string> = {
	"ipc.dureRun.antigravityFirstSetup":
		"{account} 的 Antigravity 初始设置尚未完成。请用此账号启动一个没有任务的智能体，在其终端中回答问题，或以 Chat 模式启动此智能体。然后重试。",
	"ipc.dureRun.antigravityUnchanged":
		"未做任何更改。{account} 的 Antigravity 初始设置尚未完成。请用此账号启动一个没有任务的智能体，在其终端中回答问题后重试。",
	"ipc.dureRun.antigravitySchedule": "Antigravity 初始设置尚未完成。",
	"ipc.dureRun.antigravitySetupInTerminal":
		"{account} 的 Antigravity 初始设置尚未完成。请在智能体的终端中回答问题。请勿重新发送任务。",
	"ipc.dureRun.providerNotFound":
		"运行此智能体的位置未安装其 CLI，或 CLI 不在 PATH 中。请在那里安装，然后重试。",
	"ipc.dureRun.providerNotExecutable":
		"提供商的可执行文件无法运行。请检查执行主机上的文件路径和执行权限，然后重试此请求。",
	"ipc.dureRun.providerLookupFailed":
		"Dure 无法检查执行主机上的提供商可执行文件。请检查路径和访问权限，然后重试此请求。",
	"ipc.dureRun.providerPathMissing":
		"执行主机上的 PATH 不可用。请恢复 PATH，然后重试此请求。",
	"ipc.browser.invalidResponse": "无法读取浏览器状态。请刷新 pane。",
	"ipc.browser.connectionChanged":
		"浏览器连接已更改。请重新连接并选择浏览器。",
	"ipc.browser.unavailable":
		"此浏览器已不可用。请重新连接并选择浏览器。",
	"ipc.browser.developmentRequired": "请更新所选服务器并重新连接以使用Browser。",
	"ipc.browser.runtimeRequired": "请下载浏览器运行时，以在此服务器上使用Browser。",
	"ipc.browser.requestFailed": "浏览器请求未完成。请先检查状态，再重试。",
	"ipc.agentConversation.invalidResponse": "代理对话响应无效。",
	"ipc.agentConversation.requestFailed": "代理对话请求失败。",
	"ipc.agentRuntime.invalidResponse": "代理运行时的响应无效。",
	"ipc.agentRuntime.requestFailed": "代理运行时请求失败。",
	"ipc.agentNotices.invalidResponse": "智能体消息的响应无效。",
	"ipc.agentNotices.requestFailed": "智能体消息请求失败。",
	"ipc.agentConversation.deliveryUnconfirmed": "无法确认消息是否已送达。再次发送前请查看对话。",
	"ipc.dureBackend.generationChanged": "Dure 后端世代已变化。请使用同一请求重试。",
	"ipc.dureBackend.operationNotListed": "此版本的 Dure 无法执行此操作。请更新 Dure 后重试。",
	"ipc.dureBackend.projectRootUnsafe": "项目文件夹必须是你拥有、以不含符号链接的真实路径指定且其他用户无法写入的目录。请修复该文件夹或选择其他文件夹后重试。",
	"ipc.dureBackend.projectRootWritableByOthers": "其他用户可以写入此项目文件夹，因此 Dure 不会在其中运行智能体。请使用 chmod go-w <project-folder> 移除其写入权限后重试。仅当该文件夹所属组为你的私有组时，才允许组写入权限。",
	"ipc.dureBackend.stoppedOnTheWay": "无法通过跳板机连接到后端。可在“设置”→“{page}”中查看原因。",
	"ipc.dureCoordinator.bindingMismatch": "协调者绑定响应与当前窗格不一致。",
	"ipc.dureDelegation.invalidResponse": "Dure 后端返回了无效的委派响应。",
	"ipc.dureDelegation.receiptMismatch": "Dure 后端返回了与请求不一致的委派回执。",
	"ipc.dureDelegation.requestFailed": "Dure 委派请求失败。",
	"ipc.dureDispatch.inspectionReceiptMismatch": "Dure Dispatch 检查回执与精确会话不一致。",
	"ipc.dureDispatch.rebindReceiptMismatch": "Dure Dispatch 重新绑定回执与日志所选会话不一致。",
	"ipc.dureOrchestration.apiResponseMismatch": "Dure 编排 API 响应与请求不一致。",
	"ipc.dureOrchestration.authorityGenerationChanged": "Dure 编排权限世代已变化，正在重新同步收件箱。",
	"ipc.dureOrchestration.invalidResponse": "Dure 编排响应格式不正确。",
	"ipc.dureOrchestration.receiptContractMismatch": "Dure 编排回执与契约不一致。",
	"ipc.dureOrchestration.requestFailed": "Dure 编排请求失败。",
	"ipc.dureOrchestration.responseMismatch": "Dure 编排响应与请求不一致。",
	"ipc.dureRun.invalidResponse": "Dure 后端返回了无效的 Run 响应。",
	"ipc.dureRun.promptUncertain": "智能体已启动，但没有确认收到提示。再次发送前请查看它的终端。",
	"ipc.dureRun.receiptMismatch": "Dure 后端返回了与请求不一致的 Run 回执。",
	"ipc.dureRun.requestFailed": "对 Dure 后端的 Run 请求失败。",
	"ipc.browser.installationFailed": "浏览器安装未完成。请检查连接并重试。",
	"ipc.browser.platformUnavailable": "Browser目前仅支持Apple Silicon Mac。",
	"ipc.browser.profileNeedsRecovery": "正在等待确认之前的浏览器已退出。恢复配置文件可检查所有权并保留已保存的登录信息。",
	"ipc.browser.profileRestartRequired": "请保存工作并重启运行此服务器的计算机，然后再次恢复配置文件。仅重启 Dure 不够。已保存的登录信息会保留。",
	"ipc.browser.profileOwnerLive": "此配置文件仍有活动所有者，或正在恢复。请通过所属服务器关闭其浏览器，然后再次尝试恢复。",
	"ipc.browser.profileRecoveryUnconfirmed": "无法确认配置文件的写入进程。请保留配置文件并检查服务器诊断信息。",
};
