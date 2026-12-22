# Banco de dados local

O app guarda o espelho da caixa num arquivo SQLite criptografado com SQLCipher (Arq 8), em `%LOCALAPPDATA%\io.github.lubjr.triador\triador.db`. A chave fica no Gerenciador de Credenciais do Windows, nunca em arquivo.

## Migrações

- Cada mudança no esquema é um arquivo SQL numerado em `crates/store/migrations/`, como `0001_mirror.sql`.
- O `user_version` do banco diz quantas migrações já rodaram. Na abertura, o app roda as que faltam, em ordem, numa transação só: se uma falhar, o banco fica como estava.
- Uma migração que já está na `main` nunca é editada. Para mudar o esquema, crie a próxima e ponha o arquivo na lista `MIGRATIONS` de `crates/store/src/migrations.rs`. Um teste guarda a impressão digital de cada migração publicada e falha se alguém editar uma delas.
- Um banco feito por uma versão mais nova do app é recusado, para não perder dado.

## Convenções

- Datas em texto RFC 3339, em UTC.
- Sim ou não em 0 e 1.
- Tabelas `STRICT`, com chaves estrangeiras ligadas em toda conexão.
- Nada é apagado do banco no M2. Apagar a cópia local (RF30) é do M5.

## Tabelas (versão 7)

| Tabela | O que guarda |
|---|---|
| `accounts` | Uma conta conectada: o provedor (`outlook`) e o ID da conta nele. |
| `folders` | As pastas acompanhadas, pelo papel: `inbox` (Caixa de Entrada), `deleted` (Itens Excluídos), `look` (Vale uma olhada), `promotions` (Promoções e avisos) e `dangerous` (Perigosos), com o ID da pasta no provedor. Um papel por conta. |
| `emails` | Um e-mail: ID imutável no provedor, conta, pasta que o Outlook informou (`outlook_folder_id`), pasta que o app mostra (`shown_folder_id`), marca de fora das pastas acompanhadas (`outside_tracked`), data de chegada, remetente, assunto, tamanho, se tem anexo, `webLink`, `List-Unsubscribe`, `Precedence` (desde a versão 3; vazio nos e-mails gravados antes), os `Authentication-Results` em lista JSON e o estado da triagem (`triage`, desde a versão 6): `pending`, `done` ou `stopped` (parada por erro de configuração), vazio quando a triagem não olha o e-mail. |
| `bodies` | O corpo de cada e-mail, à parte, para a lista não carregar corpos. |
| `delta_state` | O cursor da leitura incremental de cada pasta. |
| `operations` | A fila de operações: o e-mail, a pasta de origem e a de destino, e o estado (`pending`, `done` ou `discarded`). Quando uma operação é feita, a pasta do Outlook do e-mail passa a ser a de destino, para a próxima operação do mesmo e-mail sair dali. |
| `first_organization` | A primeira organização de cada conta: desde quando, estado (`running`, `paused` ou `finished`), feitos e total. Cada página da Caixa de Entrada grava os e-mails, os movimentos e o progresso na mesma transação. |
| `sender_lists` | As listas "sempre importante" (`important`) e "sempre tirar da caixa" (`remove`) de cada conta: um endereço ou um domínio, em minúsculas e com o domínio em Punycode, a lista, quem pôs (`setup` ou `user`) e quando. Cada valor fica numa lista só; pôr na outra muda de lista. Domínio de e-mail público (gmail.com, outlook.com, uol.com.br e afins) é recusado: dele só entram endereços. |
| `local_rules` | As regras locais (RN04) de cada conta: o endereço do remetente, em minúsculas, o padrão de assunto (minúsculas, sem acento, número, nome de mês, pontuação nem "Re:" na frente), a categoria, de onde veio a correção (`app` ou `outlook`) e quando. Uma regra por remetente e padrão; a correção mais nova substitui a anterior. Quem escreve é o M6; no M3 a tabela fica vazia. |
| `classifications` | A classificação de cada e-mail (M3-12), uma só por e-mail: categoria, camada que decidiu (ou `teto`, o teto de custo do mês do M3-16, que só grava Vale uma olhada, sem chamar a IA), confiança (só quando foi a IA, de 0 a 1), motivo, tipo, se é código de acesso, e o modelo e os tokens de entrada, saída e raciocínio quando foi a IA, com a data. Desde a versão 7, um código de acesso guarda também a hora de saída da caixa (`leaves_at`), que some quando o movimento dele entra na fila. O motivo da IA pode citar o e-mail: é lido como `Sensitive`, mostrado como texto puro e nunca vai a log. |
| `email_search` | Índice FTS5 por nome e endereço do remetente e por assunto, sem acento. Ele guarda só os termos; gatilhos em `emails` o mantêm igual à tabela. |

## Gravação do espelho

O módulo `triador_store::mirror` grava cada página da leitura incremental de uma pasta numa transação só, com o cursor dela. Se algo falhar no meio, nem os e-mails nem o cursor ficam, e a próxima rodada lê a mesma página de novo. Gravar a mesma página duas vezes dá o mesmo banco.

- E-mail novo entra com o corpo. E-mail que já existe não é duplicado.
- E-mail que sai de uma pasta acompanhada fica marcado como fora delas, até a leitura de outra pasta mostrar ele lá. A ordem das páginas não importa.
- A pessoa pode mover um e-mail entre a leitura incremental e a leitura dos detalhes. Se os detalhes chegam com uma pasta que o app não acompanha, o e-mail entra na pasta da página, marcado como fora, e a página não falha. O mesmo vale para uma mudança que leva um e-mail conhecido a uma pasta não acompanhada. Só a pasta da própria página precisa ser acompanhada; se não for, a página falha com `UnknownFolder`.
- A pasta mostrada segue a do Outlook, menos quando há operação pendente na fila para aquele e-mail.
- Leituras: se um ID já é conhecido, a contagem por pasta e a lista de uma pasta em páginas, da mais nova para a mais antiga.

As duas pastas de cada e-mail seguem a decisão do tech lead para o M2: a fila de operações muda a pasta mostrada na hora, e só a leitura incremental muda a pasta do Outlook.

## Triagem

O módulo `triador_store::classifications` grava a triagem.

- Só e-mail que chega na Caixa de Entrada espera a triagem: entra como `pending`. E-mail que chega em outra pasta, ou fora das acompanhadas, fica sem estado. Na migração para a versão 6, os e-mails que já estavam na Caixa de Entrada ficaram pendentes.
- A classificação entra com o movimento que ela pede, numa transação só, e com a página que trouxe o e-mail quando a triagem rodou antes de gravar a página. Se algo falhar no meio, não fica classificação sem movimento nem movimento sem classificação. Importante fica na Caixa de Entrada; Vale uma olhada, Promoções e avisos e Perigosos vão para a pasta do app.
- O movimento só entra na fila se o app ainda mostra o e-mail na Caixa de Entrada: o que a pessoa moveu fica onde ela pôs.
- Uma classificação gravada não é refeita; gravar outra para o mesmo e-mail não muda nada. Reclassificar é do M4.
- Os pendentes saem em ordem de chegada, só os que o app ainda mostra na Caixa de Entrada.
- Um erro de configuração da IA para os pendentes (`stopped`); quando a configuração muda, eles voltam a `pending`.
- Um código de acesso (RN11) guarda a hora de saída: a chegada mais as horas da configuração. `queue_expired_codes` põe na fila, para Promoções e avisos, os códigos vencidos que ainda estão na Caixa de Entrada no Outlook e no app, e apaga a hora de saída, para cada código sair uma vez só. Código que já chegou vencido, como um antigo da primeira organização, vai direto.

Correções entram no marco que as usa.
