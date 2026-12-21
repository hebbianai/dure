export const files: Record<string, string> = {
	"files.transfer.fileTooLarge": "“{name}”超过 50MB，无法传输",
	"files.transfer.duplicateName": "已存在同名文件：{name}",
	"files.transfer.totalTooLarge": "文件总大小不能超过 50MB",
	"files.transfer.infoUnreadable": "无法读取文件信息",
	"files.transfer.prepareInvalid": "文件准备结果无效",
	"files.transfer.tooManyFiles": "一次最多可传输 5 个文件",
	"files.transfer.remoteUpdateRequired":
		"请更新已连接服务器上的 Hmux，以便向此会话粘贴文件。",
	"files.transfer.sessionChanged":
		"上传期间会话或 SSH 连接发生了变化。请重新粘贴文件。",
	"files.transfer.processUnavailable":
		"电脑过于繁忙，无法确认此终端中正在运行的程序，因此未粘贴。请重新粘贴文件。",
	"files.transfer.sshRouteUnsupported":
		"此 SSH 命令的选项无法安全地用于文件粘贴。请通过 Dure 的 SSH 连接打开目标服务器。",
	"files.transfer.sshTransferUnsupported":
		"无法将文件发送到服务器：Windows 版 Dure 目前还不支持在运行 SSH 的终端中发送文件。请用 scp 等其他方式复制到服务器。",
	"files.message.more": "更多",
	"files.message.saveFailed": "无法保存文件",
	"files.message.cut": "仅显示前 {size}。保存文件即可阅读全部内容。",
	"files.reveal.finder": "在 Finder 中显示",
	"files.reveal.explorer": "在资源管理器中显示",
	"files.reveal.folder": "在文件夹中显示",
};
