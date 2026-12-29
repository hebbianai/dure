export const ipc: Record<string, string> = {
	"ipc.dureRun.antigravityFirstSetup":
		"La configuración inicial de Antigravity sigue pendiente para {account}. Inicia un agente en esa cuenta sin tarea y responde a las preguntas en su terminal, o inicia este agente como Chat. Luego vuelve a intentarlo.",
	"ipc.dureRun.antigravityUnchanged":
		"No se cambió nada. La configuración inicial de Antigravity sigue pendiente para {account}. Inicia un agente en esa cuenta sin tarea, responde a las preguntas en su terminal y vuelve a intentarlo.",
	"ipc.dureRun.antigravitySchedule": "La configuración inicial de Antigravity sigue pendiente.",
	"ipc.dureRun.antigravitySetupInTerminal":
		"La configuración inicial de Antigravity sigue pendiente para {account}. Responde a las preguntas en la terminal del agente. No vuelvas a enviar la tarea.",
	"ipc.dureRun.providerNotFound":
		"La CLI de este agente no está instalada donde se ejecutaría o no está en PATH. Instálala allí y vuelve a intentarlo.",
	"ipc.dureRun.providerNotExecutable":
		"El ejecutable del proveedor no se puede ejecutar. Comprueba su ruta y permisos de ejecución en el host y vuelve a intentar esta solicitud.",
	"ipc.dureRun.providerLookupFailed":
		"Dure no pudo inspeccionar el ejecutable del proveedor en el host de ejecución. Comprueba la ruta y los permisos de acceso y vuelve a intentar esta solicitud.",
	"ipc.dureRun.providerPathMissing":
		"PATH no está disponible en el host de ejecución. Restáuralo y vuelve a intentar esta solicitud.",
	"ipc.browser.invalidResponse":
		"No se pudo leer el estado del navegador. Actualiza el pane.",
	"ipc.browser.connectionChanged":
		"La conexión del navegador ha cambiado. Vuelve a conectarte para elegir un navegador.",
	"ipc.browser.unavailable":
		"Este navegador ya no está disponible. Vuelve a conectarte para elegir un navegador.",
	"ipc.browser.developmentRequired": "Actualiza el servidor seleccionado y vuelve a conectarte para usar Browser.",
	"ipc.browser.runtimeRequired": "Descarga el entorno del navegador para usar Browser en este servidor.",
	"ipc.browser.requestFailed":
		"La solicitud del navegador no terminó. Comprueba su estado antes de intentarlo de nuevo.",
	"ipc.agentConversation.invalidResponse": "La respuesta de conversación del agente no es válida.",
	"ipc.agentConversation.requestFailed": "La solicitud de conversación del agente falló.",
	"ipc.agentRuntime.invalidResponse": "La respuesta del entorno de ejecución del agente no es válida.",
	"ipc.agentRuntime.requestFailed": "La solicitud al entorno de ejecución del agente falló.",
	"ipc.agentNotices.invalidResponse": "La respuesta con los mensajes de los agentes no es válida.",
	"ipc.agentNotices.requestFailed": "La solicitud de los mensajes de los agentes falló.",
	"ipc.agentConversation.deliveryUnconfirmed": "No se pudo confirmar la entrega del mensaje. Revisa la conversación antes de volver a enviarlo.",
	"ipc.dureBackend.generationChanged": "La generación del backend de Dure cambió. Reintenta con la misma solicitud.",
	"ipc.dureBackend.operationNotListed": "Esta versión de Dure no puede hacer esto. Actualiza Dure y vuelve a intentarlo.",
	"ipc.dureBackend.projectRootUnsafe": "La carpeta del proyecto debe ser un directorio de tu propiedad, indicado por su ruta real sin enlaces simbólicos y en el que otros usuarios no puedan escribir. Corrige la carpeta o elige otra e inténtalo de nuevo.",
	"ipc.dureBackend.sharedProjectAdvice": "Para usar una carpeta que otras cuentas pueden modificar, elígela en la ventana principal de Dure.",
	"ipc.dureBackend.sharedProjectAccount": "Otras cuentas pueden modificar esta carpeta y «{{account}}» puede iniciar sesión en este equipo. Para usarla, elígela en la ventana principal de Dure.",
	"ipc.dureBackend.sharedProjectWarning": "Otras cuentas de este equipo pueden modificar los archivos de esta carpeta.",
	"ipc.dureBackend.sharedProjectUse": "Usarla de todos modos",
	"ipc.dureBackend.sharedProjectChoose": "Elegir otra carpeta",
	"ipc.dureBackend.projectRootWritableByOthers": "Otros usuarios pueden escribir en la carpeta del proyecto, por lo que Dure no ejecutará agentes en ella. Quita su permiso de escritura con chmod go-w <project-folder> e inténtalo de nuevo. La escritura de grupo solo se acepta cuando el grupo de la carpeta es tu grupo privado.",
	"ipc.dureBackend.stoppedOnTheWay": "No se pudo conectar con el backend a través de sus hosts de salto. Configuración → {page} indica por qué.",
	"ipc.dureCoordinator.bindingMismatch": "La respuesta del enlace del coordinador no coincide con el panel actual.",
	"ipc.dureDelegation.invalidResponse": "El backend de Dure devolvió una respuesta de delegación no válida.",
	"ipc.dureDelegation.receiptMismatch": "El backend de Dure devolvió un recibo de delegación que no coincide con la solicitud.",
	"ipc.dureDelegation.requestFailed": "La solicitud de delegación de Dure falló.",
	"ipc.dureDispatch.inspectionReceiptMismatch": "El recibo de inspección de Dispatch de Dure no coincide con la sesión exacta.",
	"ipc.dureDispatch.rebindReceiptMismatch": "El recibo de reenlace de Dispatch de Dure no coincide con las sesiones seleccionadas por el journal.",
	"ipc.dureOrchestration.apiResponseMismatch": "La respuesta de la API de orquestación de Dure no coincide con la solicitud.",
	"ipc.dureOrchestration.authorityGenerationChanged": "La generación de la autoridad de orquestación de Dure cambió; se vuelve a sincronizar la bandeja de entrada.",
	"ipc.dureOrchestration.invalidResponse": "El formato de la respuesta de orquestación de Dure no es válido.",
	"ipc.dureOrchestration.receiptContractMismatch": "El recibo de orquestación de Dure no coincide con el contrato.",
	"ipc.dureOrchestration.requestFailed": "La solicitud de orquestación de Dure falló.",
	"ipc.dureOrchestration.responseMismatch": "La respuesta de orquestación de Dure no coincide con la solicitud.",
	"ipc.dureRun.invalidResponse": "El backend de Dure devolvió una respuesta de Run no válida.",
	"ipc.dureRun.promptUncertain": "El agente se inició, pero nunca confirmó el mensaje. Revisa su terminal antes de volver a enviarlo.",
	"ipc.dureRun.receiptMismatch": "El backend de Dure devolvió un recibo de Run que no coincide con la solicitud.",
	"ipc.dureRun.requestFailed": "La solicitud de Run al backend de Dure falló.",
	"ipc.browser.installationFailed": "La instalación del navegador no se completó. Comprueba la conexión e inténtalo de nuevo.",
	"ipc.browser.platformUnavailable": "Browser solo está disponible actualmente en Mac con Apple Silicon.",
	"ipc.browser.profileNeedsRecovery": "Este perfil espera a que termine su navegador anterior. Recupera el perfil para verificar quién lo usa y conservar tus sesiones guardadas.",
	"ipc.browser.profileRestartRequired": "Guarda tu trabajo y reinicia el equipo que ejecuta este servidor. Después, recupera el perfil de nuevo. Reiniciar solo Dure no basta. Tus sesiones guardadas se conservan.",
	"ipc.browser.profileOwnerLive": "Este perfil aún tiene un propietario activo o una recuperación en curso. Cierra su navegador desde el servidor correspondiente y vuelve a intentar recuperarlo.",
	"ipc.browser.profileRecoveryUnconfirmed": "Dure no pudo verificar los procesos que escriben en el perfil. Conserva el perfil y revisa el diagnóstico del servidor.",
};
