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

## Testes

Os testes usam a caixa falsa da crate `sync`, só com e-mails inventados. Ela programa quedas de rede, 429, cursor vencido, e-mail sumido e chamadas que nunca respondem, para simular o app fechando no meio.
