# Sincronização

A rodada de sincronização (`triador_sync::round::sync_folders`) lê por delta cada pasta acompanhada (Caixa de Entrada, as três pastas do app e Itens Excluídos) e grava o que mudou no espelho do banco. O banco termina como a caixa está.

## Pastas

Antes da primeira rodada, e antes de cada rodada depois dela, `triador_sync::folders::prepare_folders` confere as pastas acompanhadas:

- Grava o ID da Caixa de Entrada e dos Itens Excluídos.
- Acha ou cria na raiz da caixa as três pastas do app, com os nomes da configuração (`FolderNames`; o padrão é Vale uma olhada, Promoções e avisos e Perigosos). Rodar de novo não cria outra.
- Segue cada pasta pelo ID: se a pessoa renomeia, o app continua com ela e não cria outra.
- Se a pasta sumiu, ou a pessoa apagou e ela foi para os Itens Excluídos, o app cria de novo pelo nome da configuração. A pasta nova é lida do começo, e os e-mails da antiga ficam marcados como fora das pastas acompanhadas.

## Como uma rodada anda

- Cada pasta é lida a partir do cursor guardado. Sem cursor, a primeira leitura pode ser limitada por uma data, como os 30 dias da primeira organização.
- Em cada página, a rodada pede os detalhes só dos e-mails que o banco não conhece, numa chamada só. E-mail que só mudou de pasta não é lido de novo.
- A página é gravada com o cursor dela antes de a rodada pedir a próxima. Se a rodada para no meio, por queda de rede ou porque o app fechou, o banco fica como estava depois da última página gravada, e a rodada seguinte continua dali.
- E-mail que sumiu entre a delta e a leitura dos detalhes é pulado. A delta seguinte mostra a saída dele.
- E-mail cujos detalhes falham sozinhos, como uma resposta que o conector não entende, é pulado e contado (`failed_details`). Ele fica intocado no Outlook, só não entra no espelho nem é triado, e a rodada segue: o mesmo erro voltaria em toda rodada e travaria a pasta. Queda de rede, 429 ou novo login num e-mail param a rodada, como na chamada inteira.

## Quando a rodada para

- **Sem conexão:** para, e a próxima rodada continua.
- **429 que o cliente do Graph não resolveu sozinho:** para e devolve a espera pedida, para quem agenda a próxima rodada respeitar.
- **Novo login:** para e avisa. Nenhuma rodada deve começar antes de a pessoa entrar de novo, para não repetir o pedido em laço.
- **Pasta que o Outlook não tem mais**, como uma que a pessoa apagou: é pulada, e as outras seguem.

## Cursor vencido

A pasta é lida de novo do começo. Enquanto essa leitura não termina, cada página é gravada com o cursor vencido, então uma rodada cortada no meio recomeça a leitura do começo. No fim, o que o Outlook tinha naquela pasta e não voltou é marcado como fora das pastas acompanhadas, e só então o cursor novo é gravado. Ler de novo não duplica nenhum e-mail.

## Primeira organização

No primeiro uso, `triador_sync::first_organization::organize` lê e organiza os e-mails da Caixa de Entrada dos últimos 30 dias (`DEFAULT_DAYS`, um valor de configuração), enquanto a pessoa usa a caixa:

- Na primeira vez, guarda a data de início (agora menos 30 dias) e o total esperado, pela contagem do Outlook com a mesma data.
- Lê a Caixa de Entrada por delta, a partir dessa data. E-mails mais antigos nunca são lidos.
- Cada e-mail novo que ainda está na Caixa de Entrada passa pela triagem (veja abaixo). O que ela manda para outra pasta vai para a fila de operações.
- Cada página entra no banco junto com as classificações, os movimentos delas e o progresso (feitos e total), numa transação só. Um e-mail que a triagem não conseguiu terminar fica pendente na Caixa de Entrada e é tentado de novo na rodada seguinte.
- O progresso só cresce. Se chegam mais e-mails do que o Outlook contou, o total cresce junto; ao terminar, feitos e total ficam iguais.
- Pausar vale depois da página em andamento. Retomar segue do cursor guardado, sem duplicar nem triar de novo.
- Queda de rede, 429 ou novo login param a organização; a próxima chamada segue da última página gravada.
- A organização guarda o cursor dela à parte, na tabela `first_organization`, e não no cursor da Caixa de Entrada.
- Enquanto ela roda, a rodada deixa a Caixa de Entrada com ela.
- Com ela pausada, a rodada lê a Caixa de Entrada só a partir de quando a organização começou, com o cursor da própria Caixa de Entrada. Os e-mails novos entram no banco, e só a arrumação dos mais antigos espera (D29). O progresso fica onde parou e o `sync_status` mostra `paused`.
- Ao terminar, o cursor da organização passa a ser o da Caixa de Entrada. Os e-mails que entraram durante a pausa voltam como conhecidos e não entram de novo.

## Triagem

A triagem (`triador_sync::triage`) roda em cada rodada, na ordem:

1. Os pendentes, do mais antigo para o mais novo, antes dos novos.
2. Os e-mails da primeira organização, página a página.
3. Os e-mails novos da Caixa de Entrada, inclusive os que chegaram com a organização pausada (D41).

Para cada e-mail, ela monta os fatos com os remetentes conhecidos, as listas e as regras locais do banco, roda as camadas 1 a 5 e chama a IA só quando nenhuma decide. A classificação entra com a página e o movimento, numa transação só (M3-12). Quando a IA falha:

- **Fora do ar ou 5xx:** o e-mail fica pendente, e a rodada segue sem chamar a IA de novo.
- **429:** espera o tempo pedido (no máximo 60 s) e tenta de novo, até 3 vezes; depois fica pendente para a rodada seguinte.
- **401, 403, ou sem chave no cofre:** fica pendente, sem tentar de novo na mesma rodada.
- **400 ou 404:** a triagem para por configuração. Os pendentes da conta viram `stopped` e nenhuma chamada sai até a configuração mudar.

São até 4 chamadas à IA ao mesmo tempo (configuração), sem o modo em lote do Vertex.

O gasto do mês com a IA tem teto: US$ 2 (`monthly_cap_usd`, configuração), contando a primeira organização (M3-16). O gasto vem dos tokens das classificações da IA gravadas no mês, com o preço do modelo (`price`, ou o preço de lista do modelo configurado), então sobrevive a reiniciar o app. Acima do teto, a triagem não chama a IA: o e-mail que precisaria dela vai para Vale uma olhada, gravado com a camada `teto`, nunca para a quarentena, e as camadas 1 a 5 seguem decidindo, então uma cobrança continua em Importante. O teto volta sozinho no primeiro dia do mês seguinte (em UTC). O `sync_status` diz até quando (`aiCappedUntil`), para o M4 mostrar uma linha discreta, sem falar de custo; o log mostra o gasto do mês e o teto, sem conteúdo. O aviso ao dono é o alerta de orçamento do Google Cloud (M7).

Um código de acesso fica na Caixa de Entrada por 6 horas depois da chegada (`code_hours`, configuração; RN11). Em cada rodada, depois da leitura das pastas, os códigos vencidos que ainda estão na Caixa de Entrada no Outlook e no app vão para a fila, rumo a Promoções e avisos. Código que a pessoa moveu para outra pasta não é tocado, e um que ela traz de volta depois de sair fica onde ela pôs. Na primeira organização, código que chegou há mais de 6 horas vai direto. Um e-mail nunca é classificado duas vezes, e uma cobrança é decidida pela camada 3, então nunca sai da Caixa de Entrada.

## Fila de operações

Mover um e-mail no app muda a pasta mostrada na hora e grava a operação na fila, na mesma transação (`triador_store::queue::enqueue_move`). O Outlook recebe depois, pelo executor (`triador_sync::queue::run_queue`), que roda depois de uma rodada que terminou, em ordem, da operação mais antiga para a mais nova.

Para cada movimento, o executor olha onde a última delta viu o e-mail:

- **Na pasta de origem:** manda o movimento e marca a operação como feita pelo app.
- **Já na pasta de destino**, como quando o app fechou depois de o Outlook mover e antes de marcar: marca como feita, sem mandar de novo. O e-mail é movido uma vez só.
- **Em outra pasta acompanhada, ou sumido:** a pessoa mexeu no Outlook antes. A operação é descartada e o app mostra a pasta do Outlook (regra P6).
- **Fora das pastas acompanhadas, sem a delta dizer para onde foi:** o executor pergunta ao Outlook onde o e-mail está, com uma leitura dos detalhes. Se está no destino, a operação foi do app; se não, a pessoa venceu.

Os movimentos que precisam ir ao Outlook vão juntos, até 20 por chamada, pelo `$batch` do Graph (`MailConnector::move_messages`; M3-15).

Logo antes de cada lote, outro `$batch` lê só a pasta de cada um desses e-mails (`MailConnector::locate_messages`). Entre a delta e o lote passam segundos (a leitura das pastas e as chamadas à IA), e a pessoa pode mexer no e-mail nesse meio. Por isso só vai para o lote o e-mail que ainda está na pasta de onde o movimento sai:

- **Já no destino:** a operação é marcada como feita, sem mover.
- **Em outra pasta, ou sumido (404):** a pessoa mexeu antes. A operação é descartada, a classificação fica, e a delta seguinte mostra o e-mail onde a pessoa o pôs. O app nunca tira um e-mail de onde a pessoa o pôs.
- **Erro que o executor não entende:** só aquela operação é descartada, sem mover.

Sobra só o intervalo entre as duas chamadas, uma fração de segundo: o Graph não tem um mover condicional que feche esse intervalo. Cada resposta do lote é tratada à parte:

- **Feito:** a operação é marcada como feita.
- **E-mail sumido (404):** só aquela operação é descartada.
- **429 num item:** o cliente do Graph espera e manda de novo só os itens retidos. Se ainda vier 429 com espera de até 60 segundos, o executor espera e manda de novo só esses, até três vezes; uma espera maior para o executor com eles pendentes.
- **Recusa que o executor não entende:** descarta só aquela operação, para não segurar as seguintes.

Sem conexão ou com novo login, o executor para e as operações ficam pendentes para a próxima rodada. Depois de uma espera pedida pelo Graph, a pasta dos e-mails retidos é lida de novo antes de mandar.

Operações do mesmo e-mail rodam em ordem, cada uma saindo de onde a anterior deixou: um lote leva cada e-mail uma vez só. A operação feita fica marcada, para a delta seguinte não tratar o movimento como ação da pessoa (RF05, no M6).

## Ritmo

O agendador (`triador_sync::schedule`) decide quando as rodadas rodam (RNF14). Os valores vêm da configuração (`Rhythm`):

- Uma rodada a cada 1 minuto com a janela aberta e a cada 5 minutos sem janela. Abrir a janela pede uma rodada na hora.
- Nunca duas rodadas ao mesmo tempo. Pedidos feitos durante uma rodada viram uma rodada só, logo em seguida.
- Depois de uma queda de conexão, a próxima tentativa vem em 5 segundos, e a espera dobra a cada nova queda até o intervalo normal.
- Um 429 que chegou até a rodada faz o agendador esperar pelo menos o tempo pedido.
- Pedido de novo login: o agendador para de rodar, mesmo com a janela aberta, até o app avisar que a pessoa entrou de novo.
- O tempo vem pela porta `Clock`. O relógio do app lê a hora do sistema a cada chamada e usa o tokio só para esperar, então as datas continuam certas depois de o computador dormir com o app na bandeja. Os testes usam um relógio que segue o tempo do tokio pausado.

A rodada que o app roda (`MailRound`) confere as pastas, segue a primeira organização enquanto ela não terminou, lê as pastas acompanhadas e roda a fila. A primeira leitura de uma pasta vai só até a data da primeira organização, não pelo histórico inteiro.

## No app

- **Instância única:** abrir o app de novo mostra a janela do que já roda e encerra o segundo (plugin single-instance do Tauri, só no Windows).
- **Inicialização:** com o arquivo de configuração e um login guardado no cofre, o app abre o banco e liga o agendador. Sem um dos dois, nada roda, e o log diz por quê. O login pela interface é do M7.
- **Primeira rodada:** a primeira rodada acha a conta (o ID dela na Microsoft, nunca o endereço) e começa a primeira organização antes de ler as pastas. Sem conexão, ela espera como qualquer rodada.
- **Janela:** abrir a janela pede uma rodada e passa para o ritmo de 1 minuto. Fechar passa para 5 minutos, sem parar o agendador.
- **`sync_status`:** o comando devolve só números e palavras fixas para o M4: e-mails por pasta, progresso da primeira organização, movimentos pendentes, e-mails esperando a triagem e parados por configuração, até quando o teto de custo da IA vale, rodadas feitas e paradas, motivo da última parada, se espera login e quantos e-mails ficaram fora por falha nos detalhes.
- **IA:** com a seção `ai` na configuração e a chave do Vertex no cofre (`ApiKeyVault`), a triagem chama o Gemini. Sem uma das duas, só as camadas 1 a 5 decidem e o resto fica pendente; o log diz por quê, sem a chave.
- **Logs:** só contagens.

O arquivo de configuração é `config.json`, na pasta de configuração do app (`%APPDATA%\io.github.lubjr.triador`). Só o `client_id` é obrigatório; o resto tem padrão, e sem `ai` a triagem roda só as camadas 1 a 5:

```json
{
  "outlook": { "client_id": "<ID do app no Entra>" },
  "folders": { "look": "Vale uma olhada", "promotions": "Promoções e avisos", "dangerous": "Perigosos" },
  "first_organization_days": 30,
  "rhythm": { "window_open_seconds": 60, "window_closed_seconds": 300, "first_retry_seconds": 5 },
  "ai": { "project_id": "<projeto do Google Cloud>", "region": "us", "model": "gemini-3.5-flash-lite" },
  "triage": {
    "ai_calls_at_once": 4, "cutoffs": { "promotions": 0.85, "danger": 0.85 }, "code_hours": 6,
    "monthly_cap_usd": 2, "price": { "input": 0.30, "output": 2.50 }
  }
}
```

## Testes

Os testes usam a caixa falsa da crate `sync` e a IA falsa, só com e-mails inventados. Ela programa quedas de rede, 429, cursor vencido, e-mail sumido e chamadas que nunca respondem, para simular o app fechando no meio.
