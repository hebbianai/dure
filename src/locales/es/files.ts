export const files: Record<string, string> = {
	"files.transfer.fileTooLarge": "'{name}' supera el límite de transferencia de 50 MB",
	"files.transfer.duplicateName": "Ya existe un archivo con el mismo nombre: {name}",
	"files.transfer.totalTooLarge": "El tamaño total de los archivos no puede superar los 50 MB",
	"files.transfer.infoUnreadable": "No se pudo leer la información del archivo",
	"files.transfer.prepareInvalid": "El resultado de preparación de archivos no es válido",
	"files.transfer.tooManyFiles": "Puede transferir hasta 5 archivos a la vez",
	"files.transfer.remoteUpdateRequired":
		"Actualiza Hmux en el servidor conectado para pegar archivos en esta sesión.",
	"files.transfer.sessionChanged":
		"La sesión o la conexión SSH cambió durante la carga. Vuelve a pegar el archivo.",
	"files.transfer.processUnavailable":
		"El equipo estaba demasiado ocupado para comprobar el programa que se ejecuta en este terminal, así que no se pegó nada. Vuelve a pegar el archivo.",
	"files.transfer.sshRouteUnsupported":
		"Las opciones de este comando SSH no se pueden reutilizar de forma segura para pegar archivos. Abre el destino mediante la conexión SSH de Dure.",
	"files.transfer.sshTransferUnsupported":
		"No se pudo enviar el archivo al servidor: Dure para Windows todavía no puede hacerlo en un terminal que ejecuta SSH. Cópialo allí de otra forma, por ejemplo con scp.",
	"files.message.more": "Más",
	"files.message.saveFailed": "No se pudo guardar el archivo",
	"files.message.cut": "Se muestran los primeros {size}. Guarda el archivo para leerlo entero.",
	"files.reveal.finder": "Mostrar en Finder",
	"files.reveal.explorer": "Mostrar en el Explorador",
	"files.reveal.folder": "Mostrar en la carpeta",
};
