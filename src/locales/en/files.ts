export const filesEnglishTranslations: Record<string, string> = {
	"files.transfer.fileTooLarge": "'{name}' exceeds the 50MB transfer limit",
	"files.transfer.duplicateName": "A file with the same name already exists: {name}",
	"files.transfer.totalTooLarge": "The combined file size cannot exceed 50MB",
	"files.transfer.infoUnreadable": "The file information could not be read",
	"files.transfer.prepareInvalid": "The prepared file result is invalid",
	"files.transfer.tooManyFiles": "You can transfer up to 5 files at once",
	"files.transfer.remoteUpdateRequired":
		"Update Hmux on the connected server to paste files into this session.",
	"files.transfer.sessionChanged":
		"The session or SSH connection changed during upload. Paste the file again.",
	"files.transfer.processUnavailable":
		"The computer was too busy to check this terminal’s running program, so nothing was pasted. Paste the file again.",
	"files.transfer.sshRouteUnsupported":
		"This SSH command uses options that file paste cannot safely reuse. Open the destination through Dure’s SSH connection.",
	"files.transfer.sshTransferUnsupported":
		"Couldn’t send the file to the server: Dure for Windows can’t do that yet in a terminal running SSH. Copy it there another way, such as with scp.",
	"files.message.more": "More",
	"files.message.saveFailed": "Could not save the file",
	"files.message.cut": "Showing the first {size}. Save the file to read all of it.",
	"files.reveal.finder": "Reveal in Finder",
	"files.reveal.explorer": "Show in Explorer",
	"files.reveal.folder": "Show in folder",
};
