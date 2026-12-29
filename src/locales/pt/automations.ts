export const automations: Record<string, string> = {
	"automations.model": "Modelo",
	"automations.effort": "Esforço de raciocínio",
	"automations.providerDefault": "Padrão do provedor",
	"automations.title": "Automações",
	"automations.new": "Nova automação",
	"automations.intro":
		"Agendamentos iniciam um agente em horários definidos ou enviam instruções a um agente que você já tem. Peça a um agente para criar um ou execute {command}.",
	"automations.runtime": "Ambiente: {name}",
	"automations.empty": "Nenhuma automação ainda",
	"automations.active": "Agendada",
	"automations.paused": "Pausada",
	"automations.autoPause": "O Dure pausou o agendamento ({time}) após três execuções sem progresso. {last}",
	"automations.autoPause.row": "Pausado pelo Dure ({time})",
	"automations.autoPause.row.noTurn": "o trabalho não começou em 10 minutos",
	"automations.autoPause.row.signIn": "a última execução exigia login",
	"automations.autoPause.row.usageLimit": "a última execução atingiu o limite de uso",
	"automations.autoPause.row.question": "a última execução aguardava uma resposta",
	"automations.autoPause.row.folderTrust": "a última execução aguardava sua confiança na pasta",
	"automations.autoPause.row.startFailed": "a última execução não pôde começar",
	"automations.autoPause.noTurn": "Na última, o trabalho não começou em 10 minutos.",
	"automations.autoPause.signIn": "A última exigia login.",
	"automations.autoPause.usageLimit": "A última atingiu o limite de uso.",
	"automations.autoPause.question": "A última aguardava uma resposta.",
	"automations.autoPause.folderTrust": "A última aguardava sua confirmação de confiança na pasta.",
	"automations.autoPause.startFailed": "A última não pôde começar.",
	"automations.blocked.noTurn": "O trabalho não começou nos primeiros 10 minutos",
	"automations.blocked.signIn": "Era preciso fazer login",
	"automations.blocked.question": "Era preciso responder",
	"automations.blocked.folderTrust": "Era preciso confirmar se a pasta era confiável",
	"automations.blocked.unknown": "Execução bloqueada por um motivo desconhecido",
	"automations.limited": "Exibindo até 128 itens.",
	"automations.flow": "Fluxo",
	"automations.trigger": "Gatilho",
	"automations.agent": "Agente",
	"automations.runTitle": "Tarefa agendada · {id}",
	"automations.result": "Resultado",
	"automations.retainedReport": "Relatório salvo",
	"automations.flowScope":
		"Um agente agendado com um relatório por execução. Selecione uma etapa para configurá-la.",
	"automations.expression": "Agendamento",
	"automations.cronHelp":
		"Cron de cinco campos: minuto, hora, dia, mês, dia da semana. Exemplo: 0 9 * * 1-5.",
	"automations.timezone": "Fuso horário",
	"automations.activation": "Execuções agendadas",
	"automations.runtimeHelp":
		"O ambiente deve estar ativo no horário agendado. Pausar impede novos disparos, sem interromper execuções em andamento.",
	"automations.project": "Projeto",
	"automations.noProjects":
		"Registre um projeto neste ambiente para criar uma automação.",
	"automations.chooseProject": "Escolha um projeto",
	"automations.provider": "Provedor do agente",
	"automations.prompt": "Instruções",
	"automations.permissions": "Permissões",
	"automations.defaultPermissions": "Padrões do provedor",
	"automations.requireApprovals": "Solicitar aprovação",
	"automations.skipPermissions": "Ignorar confirmações de permissão",
	"automations.isolatedWorktree": "Worktree Git isolado (padrão)",
	"automations.noWorktree": "Pasta do projeto (sem worktree)",
	"automations.noWorktreeHelp":
		"As execuções compartilham a pasta registrada do projeto. Git não é necessário; os arquivos não são isolados entre execuções. Requer um backend atualizado.",
	"automations.worktreeHelp":
		"Cada execução usa um worktree Git separado e as credenciais configuradas do agente.",
	"automations.resultHelp":
		"Os relatórios ficam vinculados à execução original. Consulte-os em Execuções. Iniciar um agente não significa concluir; receber um relatório não comprova sucesso.",
	"automations.runs": "Execuções",
	"automations.recentRuns": "Execuções recentes",
	"automations.noRuns": "Nenhuma execução ainda",
	"automations.manual": "Manual",
	"automations.scheduled": "Agendada",
	"automations.runRevision": "Versão da configuração {revision}",
	"automations.noReport": "Nenhum relatório recebido para esta execução.",
	"automations.stoppedBeforeReport": "Esta execução parou antes de poder enviar o relatório.",
	"automations.session": "Sessão",
	"automations.workspace": "Espaço de trabalho",
	"automations.saveFirst": "Salve a configuração antes de executar.",
	"automations.name": "Nome",
	"automations.pause": "Pausar agendamento",
	"automations.resume": "Retomar agendamento",
	"automations.testRun": "Executar",
	"automations.reportReceived": "Relatório recebido",
	"automations.awaitingDecision": "Aguardando decisão",
	"automations.startFailed": "Falha ao iniciar",
	"automations.queued": "Na fila",
	"automations.awaitingReport": "Iniciada · aguardando relatório",
	"automations.invalidResponse":
		"O ambiente retornou uma resposta de automação inválida.",
	"automations.requestFailed":
		"Não foi possível acessar o ambiente de automação.",
	"automations.conflict":
		"Esta automação foi alterada em outro lugar. Feche o editor e atualize a lista.",
	"automations.retryHelp":
		"O resultado não foi confirmado. Tentar novamente envia a mesma solicitação sem duplicá-la.",
	"automations.closeUncertain":
		"Fechar com uma solicitação não confirmada? Ela ainda pode ser concluída.",
	"automations.discardQuestion": "Descartar alterações não salvas?",
	"automations.graph.projectLookupFailed":
		"A lista de projetos está indisponível. Informe um diretório nas etapas Command.",
	"automations.graph.editor": "Editor",
	"automations.graph.draft": "Rascunho",
	"automations.graph.pause": "Pausar automação",
	"automations.graph.active": "Ativo",
	"automations.graph.saveDraft": "Salvar rascunho",
	"automations.graph.activate": "Ativar versão",
	"automations.graph.draftVersion": "Rascunho · versão ativa {version}",
	"automations.graph.version": "Versão {version}",
	"automations.graph.stepCount": "Etapas: {count}",
	"automations.graph.retiring":
		"Na próxima versão, as automações com etapas não poderão mais ser abertas nem executadas. Os agendamentos continuam: peça a um agente para criar um para o mesmo trabalho.",
	"automations.graph.manual": "Manual",
	"automations.graph.schedule": "Agendamento",
	"automations.graph.canvas": "Tela do fluxo",
	"automations.graph.addStep": "Adicionar etapa",
	"automations.graph.addStepHelp":
		"Selecione uma etapa e adicione outra para conectá-las. Mapeie as saídas nas configurações.",
	"automations.graph.emptyCanvas":
		"Adicione um comando ou agente, ou comece pela revisão diária.",
	"automations.graph.selectStep":
		"Selecione uma etapa para ver as configurações.",
	"automations.graph.selectToConfigure": "Selecione para configurar",
	"automations.graph.needsSetup": "Requer configuração",
	"automations.graph.stepSettings": "Configurações da etapa",
	"automations.graph.stepName": "Nome da etapa",
	"automations.graph.advanced": "Configurações avançadas",
	"automations.graph.runAfter": "Executar após",
	"automations.graph.addConnection": "Adicionar dependência",
	"automations.graph.mappedConnection":
		"Esta conexão fornece uma entrada mapeada. Altere a origem para removê-la.",
	"automations.graph.removeConnection": "Remover conexão",
	"automations.graph.deleteStep": "Remover etapa",
	"automations.graph.deleteConfirm": "Remover esta etapa?",
	"automations.graph.closeEditor": "Fechar editor",
	"automations.graph.inputSource": "Origem de {field}",
	"automations.graph.literal": "Inserir um valor",
	"automations.graph.missingSource": "Referência de saída ausente",
	"automations.graph.schemaOnly":
		"Apenas o campo de saída. Os valores reais aparecem após executar.",
	"automations.graph.directoryHelp":
		"Escolha um projeto ou informe um diretório absoluto neste ambiente.",
	"automations.graph.scriptHelp":
		"Executa com /bin/sh. Os dados mapeados são enviados pela entrada padrão.",
	"automations.graph.chooseProvider": "Escolher provedor",
	"automations.graph.zoomIn": "Ampliar",
	"automations.graph.zoomOut": "Reduzir",
	"automations.graph.fitView": "Ajustar fluxo",
	"automations.graph.keyboardHelp":
		"Enter seleciona uma etapa. As setas a movem. Altere conexões nas configurações.",
	"automations.graph.connectionHelp":
		"As conexões indicam dependências. Edite-as nas configurações da etapa.",
	"automations.graph.nodeMoved": "Etapa movida para {x}, {y}.",
	"automations.graph.connectionPoint": "Ponto de conexão",
	"automations.graph.stepResult": "Resultado da etapa",
	"automations.graph.inputs": "Entradas",
	"automations.graph.outputs": "Saídas",
	"automations.graph.noRuns": "Nenhuma execução ainda",
	"automations.graph.notStarted": "Esta etapa não foi iniciada.",
	"automations.graph.waitingOutput": "Aguardando a saída desta etapa.",
	"automations.graph.fromStep": "De {name} · {field}",
	"automations.graph.failedHelp":
		"Falha na etapa: {code}. As etapas seguintes não foram executadas.",
	"automations.graph.uncertainHelp":
		"Resultado desconhecido: {code}. Verifique os efeitos antes de executar novamente.",
	"automations.graph.activeHelp":
		"As execuções manuais usam o rascunho salvo. As execuções agendadas usam a versão ativa.",
	"automations.graph.draftHelp":
		"Salve um rascunho para executá-lo uma vez. Ative uma versão para habilitar o agendamento.",
	"automations.graph.dailyReview": "Revisão diária",
	"automations.graph.collectChanges": "Coletar alterações recentes",
	"automations.graph.reviewChanges": "Revisar alterações",
	"automations.graph.reviewPrompt":
		"Revise as alterações fornecidas das últimas 24 horas. Inspecione o código relevante e relate riscos concretos, evidências e verificações sugeridas. Não faça merge nem implante alterações.",
	"automations.graph.actions.agent": "Agente",
	"automations.graph.actions.command": "Comando",
	"automations.graph.states.pending": "Não iniciado",
	"automations.graph.states.started": "Em execução",
	"automations.graph.states.running": "Em execução",
	"automations.graph.states.completed": "Concluído",
	"automations.graph.states.failed": "Falhou",
	"automations.graph.states.uncertain": "Resultado desconhecido",
	"automations.graph.fields.script": "Comando shell",
	"automations.graph.fields.directory": "Diretório de trabalho",
	"automations.graph.fields.projectId": "Projeto",
	"automations.graph.fields.providerId": "Provedor do agente",
	"automations.graph.fields.prompt": "Instruções",
	"automations.graph.fields.input": "Contexto de entrada",
	"automations.graph.fields.stdin": "Entrada padrão",
	"automations.graph.fields.stdout": "Saída padrão",
	"automations.graph.fields.stderr": "Saída de erro",
	"automations.graph.fields.exitCode": "Código de saída",
	"automations.graph.fields.resultMarkdown": "Relatório do agente",
	"automations.graph.fields.timeoutSeconds": "Tempo limite em segundos",
	"automations.graph.fields.executionProfile": "Perfil de execução (JSON)",
	"automations.graph.fields.permissionMode": "Permissões",
	"automations.graph.issues.missingInput": "Escolha ou insira esta entrada.",
	"automations.graph.issues.missingOutput":
		"A saída de origem está ausente ou é opcional. Escolha outro campo.",
	"automations.graph.issues.typeMismatch": "O tipo desta saída é incompatível.",
	"automations.graph.issues.literalRequired":
		"Insira um valor fixo para esta configuração.",
	"automations.graph.issues.cycle":
		"As conexões formam um ciclo. Remova uma dependência.",
	"automations.graph.issues.unsupportedAction":
		"Esta versão da ação não está disponível neste ambiente.",
	"automations.graph.issues.locationRequired":
		"Escolha um projeto ou um diretório absoluto existente.",
	"automations.graph.issues.timeoutInvalid":
		"Use 1–300 segundos para comandos ou 1–86400 para agentes.",
	"automations.graph.issues.projectUnavailable":
		"Este projeto não está registrado no ambiente selecionado.",
	"automations.graph.issues.requiredValue":
		"Insira texto não vazio dentro do limite da ação.",
	"automations.graph.issues.empty": "Adicione uma etapa para começar.",
	"automations.graph.issues.revisionConflict":
		"O fluxo foi alterado em outro lugar. Reabra para carregar a versão mais recente.",
	"automations.graph.issues.invalid": "Verifique esta configuração ({code}).",
	"automations.runtimeUnavailable":
		"Estado de execução indisponível · aguardando relatório",
	"automations.exitedWithoutReport":
		"Provedor encerrado · nenhum relatório recebido",
	"automations.inputRequired": "Aguardando entrada · aguardando relatório",
	"automations.approvalRequired": "Aguardando aprovação · aguardando relatório",
	"automations.providerError":
		"O provedor precisa de atenção · aguardando relatório",
	"automations.providerStarting":
		"Provedor iniciando · confira os avisos de início da sessão",
	"automations.providerWorking": "Trabalhando · aguardando relatório",
	"automations.providerWaiting":
		"Provedor aguardando · confira a sessão · aguardando relatório",
	"automations.chatIdle": "Ocioso · aguardando relatório",
	"automations.turnFailed": "Turno com falha · aguardando relatório",
	"automations.signedOut": "Sessão encerrada · aguardando relatório",
	"automations.asleep": "Em repouso · nenhum relatório recebido",
	"automations.stopped": "Parado · nenhum relatório recebido",
	"automations.projectTrustRequired":
		"Não iniciada: o Claude não confia na pasta dela e o Dure não estava aberto para perguntar a você. Use “Executar” e o Dure perguntará.",
	"automations.folderWaits": "Aguarda sua resposta sobre a pasta dela",
	"automations.folderNotTrusted": "Não iniciada: você não confiou na pasta dela",
	"automations.folderWaitsHere": "Aguarda sua resposta sobre esta pasta:",
	"automations.folderSkipped": "Ignorada: uma execução anterior aguardava sua resposta sobre a pasta dela",
	"automations.skippedRuns": "{count} execuções",
	"automations.pausedNotTrusted": "Em pausa: você não confiou na pasta dela",
	"automations.sendsTo": "Envia para {name}",
	"automations.pausedAgentGone": "Em pausa: {name} foi encerrado ou removido",
	"automations.agentPrompt.agent": "Envia para",
	"automations.agentPrompt.help":
		"As instruções ocupam um turno próprio. Enquanto o agente trabalha, tem uma pergunta aberta ou está parado em um limite, elas aguardam, e as seguintes são unidas a elas. Se o agente for encerrado ou removido, o agendamento é pausado.",
	"automations.agentPrompt.flowScope":
		"Instruções para um agente que você já tem, enviadas a cada horário agendado. Selecione uma etapa para configurá-la.",
	"automations.agentPrompt.runtimeHelp":
		"O ambiente deve estar ativo no horário agendado. Pausar impede novos envios; instruções agendadas que ainda aguardam não são enviadas.",
	"automations.agentPrompt.result": "Na conversa do agente",
	"automations.agentPrompt.resultHelp":
		"O agente responde na própria conversa, e nada é salvo aqui. Abra Execuções para ver se cada envio aconteceu.",
	"automations.agentPrompt.sent": "Enviado",
	"automations.agentPrompt.notSent": "Não enviado",
	"automations.agentPrompt.merged":
		"Unido a um envio anterior que ainda aguardava",
	"automations.agentPrompt.withdrawn":
		"Não enviado: foi retirado da fila do agente",
	"automations.agentPrompt.outdated":
		"Não enviado: enquanto aguardava, o agendamento foi pausado, excluído ou alterado",
	"automations.agentPrompt.agentEnded":
		"Não enviado: o agente foi encerrado ou removido, então o agendamento está em pausa",
	"automations.agentPrompt.agentNotFound":
		"Não enviado: o ambiente não tem esse agente, então o agendamento está em pausa",
	"automations.agentPrompt.waiting": "Aguardando o agente",
	"automations.agentPrompt.waits.working":
		"Aguardando: o agente está trabalhando",
	"automations.agentPrompt.waits.question":
		"Aguardando: o agente tem uma pergunta aberta",
	"automations.agentPrompt.waits.approval":
		"Aguardando: o agente tem uma aprovação pendente",
	"automations.agentPrompt.waits.signedOut":
		"Aguardando: o agente está com a sessão encerrada",
	"automations.agentPrompt.waits.stopped":
		"Aguardando: o agente está parado em um erro ou limite",
	"automations.agentPrompt.waits.asleep": "Aguardando: o agente está em repouso",
	"automations.agentPrompt.waits.loginAtLimit":
		"Aguardando: a conta do agente atingiu o limite de uso",
	"automations.agentPrompt.waits.couldNotStart":
		"Aguardando: não foi possível iniciar o agente",
	"automations.agentPrompt.waits.starting":
		"Aguardando: o agente está iniciando",
	"automations.agentPrompt.waits.sessionEnded":
		"Aguardando: a sessão de terminal do agente terminou",
	"automations.agentPrompt.answersThere":
		"O agente responde na própria conversa.",
	"automations.agentPrompt.waitsHelp":
		"É enviado como um turno próprio quando o agente puder recebê-lo. Os envios seguintes deste agendamento são unidos a este.",
	"automations.agentPrompt.prompt": "Instruções",
	"automations.agentPrompt.resumeAgent":
		"Retome {name} e depois retome este agendamento.",
	"automations.agentPrompt.replace":
		"Peça a um agente para remover este agendamento ou criar um para outro agente.",
	"automations.agentPrompt.notChanged":
		"Nada mudou: o agente deste agendamento foi encerrado ou removido.",
	"automations.autoPause.row.projectAccounts": "a conta da última execução não está entre as contas do projeto",
	"automations.autoPause.projectAccounts": "A última execução não pôde iniciar: {account} não é uma das contas de {project}. Escolha outra conta ou adicione {account} ao projeto.",
	"automations.blocked.projectAccounts": "A conta não faz parte das contas deste projeto",
};
