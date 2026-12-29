export const automations: Record<string, string> = {
	"automations.model": "Modelo",
	"automations.effort": "Esfuerzo de razonamiento",
	"automations.providerDefault": "Predeterminado del proveedor",
	"automations.title": "Automatizaciones",
	"automations.new": "Nueva automatización",
	"automations.intro":
		"Las programaciones inician un agente a horas fijas o envían instrucciones a un agente que ya tienes. Pide a un agente que cree una o ejecuta {command}.",
	"automations.runtime": "Entorno: {name}",
	"automations.empty": "Aún no hay automatizaciones",
	"automations.active": "Programada",
	"automations.paused": "Pausada",
	"automations.autoPause": "Dure pausó la programación ({time}) tras tres ejecuciones sin avances. {last}",
	"automations.autoPause.row": "Pausada por Dure ({time})",
	"automations.autoPause.row.noTurn": "el trabajo no empezó en 10 minutos",
	"automations.autoPause.row.signIn": "la última ejecución requería iniciar sesión",
	"automations.autoPause.row.usageLimit": "la última ejecución alcanzó el límite de uso",
	"automations.autoPause.row.question": "la última ejecución esperaba una respuesta",
	"automations.autoPause.row.folderTrust": "la última ejecución esperaba tu confianza en la carpeta",
	"automations.autoPause.row.startFailed": "la última ejecución no pudo iniciarse",
	"automations.autoPause.noTurn": "En la última, el trabajo no empezó en los primeros 10 minutos.",
	"automations.autoPause.signIn": "La última requería iniciar sesión.",
	"automations.autoPause.usageLimit": "La última alcanzó el límite de uso.",
	"automations.autoPause.question": "La última esperaba una respuesta.",
	"automations.autoPause.folderTrust": "La última esperaba que confirmaras si confiabas en la carpeta.",
	"automations.autoPause.startFailed": "La última no pudo iniciarse.",
	"automations.blocked.noTurn": "El trabajo no empezó en los primeros 10 minutos",
	"automations.blocked.signIn": "Se necesitaba iniciar sesión",
	"automations.blocked.question": "Se necesitaba una respuesta",
	"automations.blocked.folderTrust": "Había que confirmar si se confiaba en la carpeta",
	"automations.blocked.unknown": "Ejecución bloqueada por un motivo desconocido",
	"automations.limited": "Se muestran hasta 128 elementos.",
	"automations.flow": "Flujo",
	"automations.trigger": "Disparador",
	"automations.agent": "Agente",
	"automations.runTitle": "Tarea programada · {id}",
	"automations.result": "Resultado",
	"automations.retainedReport": "Informe guardado",
	"automations.flowScope":
		"Un agente programado con un informe por ejecución. Selecciona un paso para configurarlo.",
	"automations.expression": "Horario",
	"automations.cronHelp":
		"Cron de cinco campos: minuto, hora, día, mes, día semanal. Ejemplo: 0 9 * * 1-5.",
	"automations.timezone": "Zona horaria",
	"automations.activation": "Ejecuciones programadas",
	"automations.runtimeHelp":
		"El entorno debe estar activo a la hora programada. Pausar detiene futuros disparadores, no las ejecuciones en curso.",
	"automations.project": "Proyecto",
	"automations.noProjects":
		"Registra un proyecto en este entorno para crear una automatización.",
	"automations.chooseProject": "Elige un proyecto",
	"automations.provider": "Proveedor del agente",
	"automations.prompt": "Instrucciones",
	"automations.permissions": "Permisos",
	"automations.defaultPermissions": "Valores del proveedor",
	"automations.requireApprovals": "Solicitar aprobación",
	"automations.skipPermissions": "Omitir confirmaciones de permisos",
	"automations.isolatedWorktree": "Worktree Git aislado (predeterminado)",
	"automations.noWorktree": "Carpeta del proyecto (sin worktree)",
	"automations.noWorktreeHelp":
		"Las ejecuciones comparten la carpeta registrada del proyecto. No se requiere Git; los archivos no se aíslan entre ejecuciones. Requiere un backend actualizado.",
	"automations.worktreeHelp":
		"Cada ejecución usa un worktree de Git independiente y las credenciales configuradas del agente.",
	"automations.resultHelp":
		"Los informes se guardan con su ejecución original. Consúltalos en Ejecuciones. Iniciar un agente no significa terminar; recibir un informe no certifica el éxito.",
	"automations.runs": "Ejecuciones",
	"automations.recentRuns": "Ejecuciones recientes",
	"automations.noRuns": "Aún no hay ejecuciones",
	"automations.manual": "Manual",
	"automations.scheduled": "Programada",
	"automations.runRevision": "Versión de configuración {revision}",
	"automations.noReport": "Aún no se ha recibido un informe de esta ejecución.",
	"automations.stoppedBeforeReport": "Esta ejecución se detuvo antes de poder informar.",
	"automations.session": "Sesión",
	"automations.workspace": "Espacio de trabajo",
	"automations.saveFirst": "Guarda la configuración antes de ejecutar.",
	"automations.name": "Nombre",
	"automations.pause": "Pausar programación",
	"automations.resume": "Reanudar programación",
	"automations.testRun": "Ejecutar",
	"automations.reportReceived": "Informe recibido",
	"automations.awaitingDecision": "Esperando decisión",
	"automations.startFailed": "No se pudo iniciar",
	"automations.queued": "En cola",
	"automations.awaitingReport": "Iniciada · esperando informe",
	"automations.invalidResponse":
		"El entorno devolvió una respuesta de automatización no válida.",
	"automations.requestFailed":
		"No se pudo conectar con el entorno de automatización.",
	"automations.conflict":
		"Esta automatización cambió en otro lugar. Cierra el editor y actualiza la lista para cargar la última versión.",
	"automations.retryHelp":
		"El resultado no está confirmado. Reintentar envía la misma solicitud sin duplicarla.",
	"automations.closeUncertain":
		"¿Cerrar con una solicitud sin confirmar? Aún podría completarse.",
	"automations.discardQuestion": "¿Descartar los cambios sin guardar?",
	"automations.graph.projectLookupFailed":
		"No se pueden consultar los proyectos. Introduce un directorio en los pasos Command.",
	"automations.graph.editor": "Editor",
	"automations.graph.draft": "Borrador",
	"automations.graph.pause": "Pausar automatización",
	"automations.graph.active": "Activo",
	"automations.graph.saveDraft": "Guardar borrador",
	"automations.graph.activate": "Activar versión",
	"automations.graph.draftVersion": "Borrador · versión activa {version}",
	"automations.graph.version": "Versión {version}",
	"automations.graph.stepCount": "Pasos: {count}",
	"automations.graph.retiring":
		"En la próxima versión, las automatizaciones con pasos ya no se podrán abrir ni ejecutar. Las programaciones se mantienen: pide a un agente que cree una para el mismo trabajo.",
	"automations.graph.manual": "Manual",
	"automations.graph.schedule": "Programación",
	"automations.graph.canvas": "Lienzo del flujo",
	"automations.graph.addStep": "Añadir paso",
	"automations.graph.addStepHelp":
		"Selecciona un paso y añade otro para conectarlos. Asigna las salidas en los ajustes.",
	"automations.graph.emptyCanvas":
		"Añade un comando o agente, o empieza con la revisión diaria.",
	"automations.graph.selectStep": "Selecciona un paso para ver sus ajustes.",
	"automations.graph.selectToConfigure": "Selecciona para configurar",
	"automations.graph.needsSetup": "Requiere configuración",
	"automations.graph.stepSettings": "Ajustes del paso",
	"automations.graph.stepName": "Nombre del paso",
	"automations.graph.advanced": "Ajustes avanzados",
	"automations.graph.runAfter": "Ejecutar después de",
	"automations.graph.addConnection": "Añadir dependencia",
	"automations.graph.mappedConnection":
		"Esta conexión aporta una entrada asignada. Cambia su origen para quitarla.",
	"automations.graph.removeConnection": "Quitar conexión",
	"automations.graph.deleteStep": "Quitar paso",
	"automations.graph.deleteConfirm": "¿Quitar este paso?",
	"automations.graph.closeEditor": "Cerrar editor",
	"automations.graph.inputSource": "Origen de {field}",
	"automations.graph.literal": "Introducir un valor",
	"automations.graph.missingSource": "Referencia de salida ausente",
	"automations.graph.schemaOnly":
		"Solo se muestra el campo. Los valores reales aparecen tras ejecutar.",
	"automations.graph.directoryHelp":
		"Elige un proyecto o una carpeta absoluta en este entorno.",
	"automations.graph.scriptHelp":
		"Se ejecuta con /bin/sh. Los datos asignados se envían por la entrada estándar.",
	"automations.graph.chooseProvider": "Elegir proveedor",
	"automations.graph.zoomIn": "Acercar",
	"automations.graph.zoomOut": "Alejar",
	"automations.graph.fitView": "Ajustar flujo",
	"automations.graph.keyboardHelp":
		"Intro selecciona un paso. Las flechas lo mueven. Cambia conexiones en sus ajustes.",
	"automations.graph.connectionHelp":
		"Las conexiones indican dependencias. Edítalas en los ajustes del paso.",
	"automations.graph.nodeMoved": "Paso movido a {x}, {y}.",
	"automations.graph.connectionPoint": "Punto de conexión",
	"automations.graph.stepResult": "Resultado del paso",
	"automations.graph.inputs": "Entradas",
	"automations.graph.outputs": "Salidas",
	"automations.graph.noRuns": "Aún no hay ejecuciones",
	"automations.graph.notStarted": "Este paso no ha comenzado.",
	"automations.graph.waitingOutput": "Esperando la salida de este paso.",
	"automations.graph.fromStep": "De {name} · {field}",
	"automations.graph.failedHelp":
		"Paso fallido: {code}. Los pasos posteriores no se ejecutaron.",
	"automations.graph.uncertainHelp":
		"Resultado desconocido: {code}. Comprueba los efectos antes de otra ejecución.",
	"automations.graph.activeHelp":
		"Las ejecuciones manuales usan el borrador guardado. Las programadas usan la versión activa.",
	"automations.graph.draftHelp":
		"Guarda un borrador para ejecutarlo una vez. Activa una versión para habilitar su programación.",
	"automations.graph.dailyReview": "Revisión diaria",
	"automations.graph.collectChanges": "Recopilar cambios recientes",
	"automations.graph.reviewChanges": "Revisar cambios",
	"automations.graph.reviewPrompt":
		"Revisa los cambios de las últimas 24 horas. Inspecciona el código relevante e informa de riesgos concretos, pruebas y comprobaciones sugeridas. No fusiones ni despliegues cambios.",
	"automations.graph.actions.agent": "Agente",
	"automations.graph.actions.command": "Comando",
	"automations.graph.states.pending": "Sin iniciar",
	"automations.graph.states.started": "En ejecución",
	"automations.graph.states.running": "En ejecución",
	"automations.graph.states.completed": "Completado",
	"automations.graph.states.failed": "Fallido",
	"automations.graph.states.uncertain": "Resultado desconocido",
	"automations.graph.fields.script": "Comando de shell",
	"automations.graph.fields.directory": "Directorio de trabajo",
	"automations.graph.fields.projectId": "Proyecto",
	"automations.graph.fields.providerId": "Proveedor del agente",
	"automations.graph.fields.prompt": "Instrucciones",
	"automations.graph.fields.input": "Contexto de entrada",
	"automations.graph.fields.stdin": "Entrada estándar",
	"automations.graph.fields.stdout": "Salida estándar",
	"automations.graph.fields.stderr": "Salida de error",
	"automations.graph.fields.exitCode": "Código de salida",
	"automations.graph.fields.resultMarkdown": "Informe del agente",
	"automations.graph.fields.timeoutSeconds": "Tiempo límite en segundos",
	"automations.graph.fields.executionProfile": "Perfil de ejecución (JSON)",
	"automations.graph.fields.permissionMode": "Permisos",
	"automations.graph.issues.missingInput":
		"Selecciona o introduce esta entrada.",
	"automations.graph.issues.missingOutput":
		"La salida de origen falta o es opcional. Elige otro campo.",
	"automations.graph.issues.typeMismatch":
		"El tipo de esta salida no es compatible.",
	"automations.graph.issues.literalRequired":
		"Introduce un valor fijo para este ajuste.",
	"automations.graph.issues.cycle":
		"Las conexiones forman un ciclo. Quita una dependencia.",
	"automations.graph.issues.unsupportedAction":
		"Esta versión de la acción no está disponible aquí.",
	"automations.graph.issues.locationRequired":
		"Elige un proyecto o un directorio absoluto existente.",
	"automations.graph.issues.timeoutInvalid":
		"Usa 1–300 segundos para comandos o 1–86400 para agentes.",
	"automations.graph.issues.projectUnavailable":
		"Este proyecto no está registrado en el entorno seleccionado.",
	"automations.graph.issues.requiredValue":
		"Introduce texto no vacío dentro del límite de la acción.",
	"automations.graph.issues.empty": "Añade un paso para empezar.",
	"automations.graph.issues.revisionConflict":
		"El flujo cambió en otro lugar. Ábrelo de nuevo para cargar la última versión.",
	"automations.graph.issues.invalid": "Revisa este ajuste ({code}).",
	"automations.runtimeUnavailable":
		"Estado de ejecución no disponible · esperando informe",
	"automations.exitedWithoutReport": "Proveedor finalizado · sin informe",
	"automations.inputRequired": "Esperando entrada · esperando informe",
	"automations.approvalRequired": "Esperando aprobación · esperando informe",
	"automations.providerError":
		"El proveedor requiere atención · esperando informe",
	"automations.providerStarting":
		"Proveedor iniciándose · revisa los avisos de inicio de la sesión",
	"automations.providerWorking": "Trabajando · esperando informe",
	"automations.providerWaiting":
		"Proveedor en espera · revisa la sesión · esperando informe",
	"automations.chatIdle": "Inactivo · esperando informe",
	"automations.turnFailed": "Turno fallido · esperando informe",
	"automations.signedOut": "Sesión cerrada · esperando informe",
	"automations.asleep": "En reposo · sin informe",
	"automations.stopped": "Detenido · sin informe",
	"automations.projectTrustRequired":
		"No se inició: Claude no confía en su carpeta y Dure no estaba abierto para preguntarte. Usa «Ejecutar» y Dure te preguntará.",
	"automations.folderWaits": "Espera tu respuesta sobre su carpeta",
	"automations.folderNotTrusted": "No iniciada: no confiaste en su carpeta",
	"automations.folderWaitsHere": "Espera tu respuesta sobre esta carpeta:",
	"automations.folderSkipped": "Omitida: una ejecución anterior esperaba tu respuesta sobre su carpeta",
	"automations.skippedRuns": "{count} ejecuciones",
	"automations.pausedNotTrusted": "En pausa: no confiaste en su carpeta",
	"automations.sendsTo": "Envía a {name}",
	"automations.pausedAgentGone": "En pausa: {name} se finalizó o se eliminó",
	"automations.agentPrompt.agent": "Envía a",
	"automations.agentPrompt.help":
		"Las instrucciones ocupan un turno propio. Mientras el agente trabaja, tiene una pregunta abierta o está detenido en un límite, esperan, y las posteriores se combinan con ellas. Si el agente se finaliza o se elimina, la programación se pausa.",
	"automations.agentPrompt.flowScope":
		"Unas instrucciones para un agente que ya tienes, enviadas a cada hora programada. Selecciona un paso para configurarlo.",
	"automations.agentPrompt.runtimeHelp":
		"El entorno debe estar activo a la hora programada. Pausar detiene los envíos futuros; las instrucciones programadas que aún esperan no se envían.",
	"automations.agentPrompt.result": "En su conversación",
	"automations.agentPrompt.resultHelp":
		"El agente responde en su propia conversación y aquí no se guarda nada. Abre Ejecuciones para ver si se hizo cada envío.",
	"automations.agentPrompt.sent": "Enviado",
	"automations.agentPrompt.notSent": "No enviado",
	"automations.agentPrompt.merged":
		"Combinado con un envío anterior que aún esperaba",
	"automations.agentPrompt.withdrawn":
		"No enviado: se retiró de la cola del agente",
	"automations.agentPrompt.outdated":
		"No enviado: mientras esperaba, la programación se pausó, se eliminó o cambió",
	"automations.agentPrompt.agentEnded":
		"No enviado: el agente se finalizó o se eliminó, así que la programación está en pausa",
	"automations.agentPrompt.agentNotFound":
		"No enviado: el entorno no tiene ese agente, así que la programación está en pausa",
	"automations.agentPrompt.waiting": "Esperando al agente",
	"automations.agentPrompt.waits.working":
		"Esperando: el agente está trabajando",
	"automations.agentPrompt.waits.question":
		"Esperando: el agente tiene una pregunta abierta",
	"automations.agentPrompt.waits.approval":
		"Esperando: el agente tiene una aprobación pendiente",
	"automations.agentPrompt.waits.signedOut":
		"Esperando: el agente tiene la sesión cerrada",
	"automations.agentPrompt.waits.stopped":
		"Esperando: el agente está detenido en un error o un límite",
	"automations.agentPrompt.waits.asleep": "Esperando: el agente está en reposo",
	"automations.agentPrompt.waits.loginAtLimit":
		"Esperando: la cuenta del agente alcanzó su límite de uso",
	"automations.agentPrompt.waits.couldNotStart":
		"Esperando: no se pudo iniciar el agente",
	"automations.agentPrompt.waits.starting":
		"Esperando: el agente se está iniciando",
	"automations.agentPrompt.waits.sessionEnded":
		"Esperando: la sesión de terminal del agente terminó",
	"automations.agentPrompt.answersThere":
		"El agente responde en su propia conversación.",
	"automations.agentPrompt.waitsHelp":
		"Se envía como un turno propio cuando el agente puede recibirlo. Los envíos posteriores de esta programación se combinan con este.",
	"automations.agentPrompt.prompt": "Instrucciones",
	"automations.agentPrompt.resumeAgent":
		"Reanuda {name} y luego reanuda esta programación.",
	"automations.agentPrompt.replace":
		"Pide a un agente que elimine esta programación o que cree una para otro agente.",
	"automations.agentPrompt.notChanged":
		"No cambió nada: el agente de esta programación se finalizó o se eliminó.",
	"automations.autoPause.row.projectAccounts": "la cuenta de la última ejecución no está entre las de su proyecto",
	"automations.autoPause.projectAccounts": "La última ejecución no pudo iniciarse: {account} no es una de las cuentas de {project}. Elige otra cuenta o añade {account} al proyecto.",
	"automations.blocked.projectAccounts": "La cuenta no pertenece a las cuentas de este proyecto",
};
