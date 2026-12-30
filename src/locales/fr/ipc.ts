export const ipc: Record<string, string> = {
	"ipc.dureRun.antigravityFirstSetup":
		"La configuration initiale d’Antigravity reste à terminer pour {account}. Lancez un agent sans tâche sur ce compte et répondez aux questions dans son terminal, ou lancez cet agent en mode Chat. Puis réessayez.",
	"ipc.dureRun.antigravityUnchanged":
		"Rien n’a changé. La configuration initiale d’Antigravity reste à terminer pour {account}. Lancez un agent sans tâche sur ce compte, répondez aux questions dans son terminal, puis réessayez.",
	"ipc.dureRun.antigravitySchedule": "La configuration initiale d’Antigravity reste à terminer.",
	"ipc.dureRun.antigravitySetupInTerminal":
		"La configuration initiale d’Antigravity reste à terminer pour {account}. Répondez aux questions dans le terminal de l’agent. Ne renvoyez pas la tâche.",
	"ipc.dureRun.providerNotFound":
		"Le CLI de cet agent n’est pas installé là où il s’exécuterait, ou n’est pas dans le PATH. Installez-le, puis réessayez.",
	"ipc.dureRun.providerNotExecutable":
		"L’exécutable du fournisseur ne peut pas s’exécuter. Vérifiez son chemin et ses droits d’exécution sur l’hôte, puis réessayez cette requête.",
	"ipc.dureRun.providerLookupFailed":
		"Dure n’a pas pu inspecter l’exécutable du fournisseur sur l’hôte d’exécution. Vérifiez le chemin et les droits d’accès, puis réessayez cette requête.",
	"ipc.dureRun.providerPathMissing":
		"PATH est indisponible sur l’hôte d’exécution. Restaurez-le, puis réessayez cette requête.",
	"ipc.browser.invalidResponse":
		"Impossible de lire l’état du navigateur. Actualisez le pane.",
	"ipc.browser.connectionChanged":
		"La connexion du navigateur a changé. Reconnectez-vous pour choisir un navigateur.",
	"ipc.browser.unavailable":
		"Ce navigateur n’est plus disponible. Reconnectez-vous pour choisir un navigateur.",
	"ipc.browser.developmentRequired": "Mettez à jour le serveur sélectionné, puis reconnectez-vous pour utiliser Browser.",
	"ipc.browser.runtimeRequired": "Téléchargez le navigateur pour utiliser Browser sur ce serveur.",
	"ipc.browser.requestFailed":
		"La requête du navigateur n’a pas abouti. Vérifiez son état avant de réessayer.",
	"ipc.agentConversation.invalidResponse": "La réponse de conversation de l’agent est invalide.",
	"ipc.agentConversation.requestFailed": "La requête de conversation de l’agent a échoué.",
	"ipc.agentRuntime.invalidResponse": "La réponse de l’environnement d’exécution de l’agent est invalide.",
	"ipc.agentRuntime.requestFailed": "La requête vers l’environnement d’exécution de l’agent a échoué.",
	"ipc.agentNotices.invalidResponse": "La réponse contenant les messages des agents n’est pas valide.",
	"ipc.agentNotices.requestFailed": "La requête des messages des agents a échoué.",
	"ipc.agentConversation.deliveryUnconfirmed": "La transmission du message n’a pas pu être confirmée. Vérifiez la conversation avant de le renvoyer.",
	"ipc.dureBackend.generationChanged": "La génération du backend Dure a changé. Réessayez avec la même requête.",
	"ipc.dureBackend.operationNotListed": "Cette version de Dure ne peut pas faire cela. Mettez Dure à jour, puis réessayez.",
	"ipc.dureBackend.projectRootUnsafe": "Le dossier du projet doit être un répertoire qui vous appartient, désigné par son chemin réel sans liens symboliques, et dans lequel d’autres utilisateurs ne peuvent pas écrire. Corrigez le dossier ou choisissez-en un autre, puis réessayez.",
	"ipc.dureBackend.sharedProjectAdvice": "Pour utiliser un dossier que d’autres comptes peuvent modifier, choisissez-le dans la fenêtre principale de Dure.",
	"ipc.dureBackend.sharedProjectAccount": "D’autres comptes peuvent modifier ce dossier et « {{account}} » peut se connecter à cet ordinateur. Pour utiliser ce dossier, choisissez-le dans la fenêtre principale de Dure.",
	"ipc.dureBackend.sharedProjectWarning": "D’autres comptes sur cet ordinateur peuvent modifier les fichiers de ce dossier.",
	"ipc.dureBackend.sharedProjectUse": "Utiliser quand même",
	"ipc.dureBackend.sharedProjectChoose": "Choisir un autre dossier",
	"ipc.dureBackend.projectRootWritableByOthers": "D’autres utilisateurs peuvent écrire dans le dossier du projet, Dure n’y exécutera donc pas d’agents. Retirez leur accès en écriture avec chmod go-w <project-folder>, puis réessayez. L’écriture par le groupe n’est acceptée que lorsque le groupe du dossier est votre groupe privé.",
	"ipc.dureBackend.stoppedOnTheWay": "Impossible de joindre le backend via ses hôtes de rebond. Paramètres → {page} indique pourquoi.",
	"ipc.dureCoordinator.bindingMismatch": "La réponse de liaison du coordinateur ne correspond pas au volet actuel.",
	"ipc.dureDelegation.invalidResponse": "Le backend Dure a renvoyé une réponse de délégation invalide.",
	"ipc.dureDelegation.receiptMismatch": "Le backend Dure a renvoyé un reçu de délégation qui ne correspond pas à la requête.",
	"ipc.dureDelegation.requestFailed": "La demande de délégation Dure a échoué.",
	"ipc.dureDispatch.inspectionReceiptMismatch": "Le reçu d’inspection Dispatch de Dure ne correspond pas à la session exacte.",
	"ipc.dureDispatch.rebindReceiptMismatch": "Le reçu de reliaison Dispatch de Dure ne correspond pas aux sessions sélectionnées par le journal.",
	"ipc.dureOrchestration.apiResponseMismatch": "La réponse de l’API d’orchestration Dure ne correspond pas à la requête.",
	"ipc.dureOrchestration.authorityGenerationChanged": "La génération de l’autorité d’orchestration Dure a changé ; resynchronisation de la boîte de réception.",
	"ipc.dureOrchestration.invalidResponse": "Le format de la réponse d’orchestration Dure est invalide.",
	"ipc.dureOrchestration.receiptContractMismatch": "Le reçu d’orchestration Dure ne correspond pas au contrat.",
	"ipc.dureOrchestration.requestFailed": "La requête d’orchestration Dure a échoué.",
	"ipc.dureOrchestration.responseMismatch": "La réponse d’orchestration Dure ne correspond pas à la requête.",
	"ipc.dureRun.invalidResponse": "Le backend Dure a renvoyé une réponse Run invalide.",
	"ipc.dureRun.promptUncertain": "L’agent a démarré mais n’a jamais confirmé l’invite. Vérifiez son terminal avant de renvoyer la demande.",
	"ipc.dureRun.receiptMismatch": "Le backend Dure a renvoyé un reçu de Run qui ne correspond pas à la requête.",
	"ipc.dureRun.requestFailed": "La requête Run au backend Dure a échoué.",
	"ipc.browser.installationFailed": "L’installation du navigateur n’a pas abouti. Vérifiez la connexion, puis réessayez.",
	"ipc.browser.platformUnavailable": "Browser est actuellement disponible uniquement sur les Mac Apple Silicon.",
	"ipc.browser.profileNeedsRecovery": "Ce profil attend la fin de son navigateur précédent. Récupérez le profil pour vérifier qui l’utilise et conserver vos connexions enregistrées.",
	"ipc.browser.profileRestartRequired": "Enregistrez votre travail et redémarrez l’ordinateur qui exécute ce serveur, puis récupérez à nouveau le profil. Redémarrer Dure seul ne suffit pas. Vos connexions enregistrées sont conservées.",
	"ipc.browser.profileOwnerLive": "Ce profil a encore un propriétaire actif ou une récupération en cours. Fermez son navigateur depuis le serveur concerné, puis réessayez.",
	"ipc.browser.profileRecoveryUnconfirmed": "Dure n’a pas pu vérifier les processus qui écrivent dans le profil. Conservez le profil et consultez le diagnostic du serveur.",
};
