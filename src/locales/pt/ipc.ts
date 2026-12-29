export const ipc: Record<string, string> = {
	"ipc.dureRun.antigravityFirstSetup":
		"A configuração inicial do Antigravity ainda está pendente para {account}. Inicie um agente nessa conta sem tarefa e responda às perguntas no terminal dele ou inicie este agente como Chat. Depois, tente novamente.",
	"ipc.dureRun.antigravityUnchanged":
		"Nada mudou. A configuração inicial do Antigravity ainda está pendente para {account}. Inicie um agente nessa conta sem tarefa, responda às perguntas no terminal dele e tente novamente.",
	"ipc.dureRun.antigravitySchedule": "A configuração inicial do Antigravity ainda está pendente.",
	"ipc.dureRun.antigravitySetupInTerminal":
		"A configuração inicial do Antigravity ainda está pendente para {account}. Responda às perguntas no terminal do agente. Não envie a tarefa novamente.",
	"ipc.dureRun.providerNotFound":
		"A CLI deste agente não está instalada onde ele seria executado ou não está no PATH. Instale-a lá e tente de novo.",
	"ipc.dureRun.providerNotExecutable":
		"O executável do provedor não pode ser executado. Verifique o caminho e as permissões de execução no host e tente esta solicitação novamente.",
	"ipc.dureRun.providerLookupFailed":
		"O Dure não conseguiu inspecionar o executável do provedor no host de execução. Verifique o caminho e as permissões de acesso e tente esta solicitação novamente.",
	"ipc.dureRun.providerPathMissing":
		"PATH não está disponível no host de execução. Restaure-o e tente esta solicitação novamente.",
	"ipc.browser.invalidResponse":
		"Não foi possível ler o estado do navegador. Atualize o pane.",
	"ipc.browser.connectionChanged":
		"A conexão do navegador mudou. Reconecte-se para escolher um navegador.",
	"ipc.browser.unavailable":
		"Este navegador não está mais disponível. Reconecte-se para escolher um navegador.",
	"ipc.browser.developmentRequired": "Atualize o servidor selecionado e reconecte para usar Browser.",
	"ipc.browser.runtimeRequired": "Baixe o navegador para usar Browser neste servidor.",
	"ipc.browser.requestFailed":
		"A solicitação do navegador não terminou. Verifique o estado antes de tentar novamente.",
	"ipc.agentConversation.invalidResponse": "A resposta da conversa do agente é inválida.",
	"ipc.agentConversation.requestFailed": "A solicitação de conversa do agente falhou.",
	"ipc.agentRuntime.invalidResponse": "A resposta do runtime do agente é inválida.",
	"ipc.agentRuntime.requestFailed": "A solicitação ao runtime do agente falhou.",
	"ipc.agentNotices.invalidResponse": "A resposta com as mensagens dos agentes é inválida.",
	"ipc.agentNotices.requestFailed": "A solicitação das mensagens dos agentes falhou.",
	"ipc.agentConversation.deliveryUnconfirmed": "Não foi possível confirmar a entrega da mensagem. Verifique a conversa antes de enviar novamente.",
	"ipc.dureBackend.generationChanged": "A geração do backend do Dure mudou. Tente novamente com a mesma solicitação.",
	"ipc.dureBackend.operationNotListed": "Esta versão do Dure não consegue fazer isso. Atualize o Dure e tente novamente.",
	"ipc.dureBackend.projectRootUnsafe": "A pasta do projeto deve ser um diretório de sua propriedade, indicado pelo caminho real sem links simbólicos e no qual outros usuários não possam gravar. Corrija a pasta ou escolha outra e tente novamente.",
	"ipc.dureBackend.sharedProjectAdvice": "Para usar uma pasta que outras contas podem alterar, escolha-a na janela principal do Dure.",
	"ipc.dureBackend.sharedProjectAccount": "Outras contas podem alterar esta pasta e “{{account}}” pode entrar neste computador. Para usar a pasta, escolha-a na janela principal do Dure.",
	"ipc.dureBackend.sharedProjectWarning": "Outras contas neste computador podem alterar os arquivos desta pasta.",
	"ipc.dureBackend.sharedProjectUse": "Usar mesmo assim",
	"ipc.dureBackend.sharedProjectChoose": "Escolher outra pasta",
	"ipc.dureBackend.projectRootWritableByOthers": "Outros usuários podem gravar na pasta do projeto, então o Dure não executará agentes nela. Remova a permissão de gravação com chmod go-w <project-folder> e tente novamente. A gravação por grupo só é aceita quando o grupo da pasta é o seu grupo privado.",
	"ipc.dureBackend.stoppedOnTheWay": "Não foi possível conectar ao backend pelos hosts de salto. Configurações → {page} mostra por quê.",
	"ipc.dureCoordinator.bindingMismatch": "A resposta do vínculo do coordenador não corresponde ao painel atual.",
	"ipc.dureDelegation.invalidResponse": "O backend do Dure retornou uma resposta de delegação inválida.",
	"ipc.dureDelegation.receiptMismatch": "O backend do Dure retornou um recibo de delegação que não corresponde à solicitação.",
	"ipc.dureDelegation.requestFailed": "A solicitação de delegação do Dure falhou.",
	"ipc.dureDispatch.inspectionReceiptMismatch": "O recibo de inspeção de Dispatch do Dure não corresponde à sessão exata.",
	"ipc.dureDispatch.rebindReceiptMismatch": "O recibo de revinculação de Dispatch do Dure não corresponde às sessões selecionadas pelo journal.",
	"ipc.dureOrchestration.apiResponseMismatch": "A resposta da API de orquestração do Dure não corresponde à solicitação.",
	"ipc.dureOrchestration.authorityGenerationChanged": "A geração da autoridade de orquestração do Dure mudou; a caixa de entrada será ressincronizada.",
	"ipc.dureOrchestration.invalidResponse": "O formato da resposta de orquestração do Dure é inválido.",
	"ipc.dureOrchestration.receiptContractMismatch": "O recibo de orquestração do Dure não corresponde ao contrato.",
	"ipc.dureOrchestration.requestFailed": "A solicitação de orquestração do Dure falhou.",
	"ipc.dureOrchestration.responseMismatch": "A resposta de orquestração do Dure não corresponde à solicitação.",
	"ipc.dureRun.invalidResponse": "O backend do Dure retornou uma resposta de Run inválida.",
	"ipc.dureRun.promptUncertain": "O agente iniciou, mas nunca confirmou o prompt. Verifique o terminal dele antes de enviar de novo.",
	"ipc.dureRun.receiptMismatch": "O backend do Dure retornou um recibo de Run que não corresponde à solicitação.",
	"ipc.dureRun.requestFailed": "A solicitação de Run ao backend do Dure falhou.",
	"ipc.browser.installationFailed": "A instalação do navegador não foi concluída. Verifique a conexão e tente novamente.",
	"ipc.browser.platformUnavailable": "Browser está disponível atualmente apenas em Macs com Apple Silicon.",
	"ipc.browser.profileNeedsRecovery": "Este perfil aguarda o encerramento do navegador anterior. Recupere o perfil para verificar quem o utiliza e manter os acessos salvos.",
	"ipc.browser.profileRestartRequired": "Salve seu trabalho e reinicie o computador que executa este servidor. Depois, recupere o perfil novamente. Reiniciar apenas o Dure não basta. Seus acessos salvos serão preservados.",
	"ipc.browser.profileOwnerLive": "Este perfil ainda tem um proprietário ativo ou uma recuperação em andamento. Feche o navegador pelo servidor responsável e tente recuperar novamente.",
	"ipc.browser.profileRecoveryUnconfirmed": "O Dure não conseguiu verificar os processos que gravam no perfil. Mantenha o perfil intacto e consulte o diagnóstico do servidor.",
};
