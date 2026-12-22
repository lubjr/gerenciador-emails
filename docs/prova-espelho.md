# Como rodar a prova do espelho

A ferramenta `prova-espelho.exe` prova o espelho da caixa de e-mail numa conta de teste. Ela faz o login, a primeira organização da Caixa de Entrada e as rodadas de sincronização, e compara cada pasta do banco com o Outlook. Ela mostra só contagens, datas e tempos. Nunca mostra assunto, remetente ou corpo, e não grava log.

Ela usa o mesmo banco, a mesma chave do banco e o mesmo login que o app. Depois da prova, o app segue de onde ela parou. Ela não tem a exclusão definitiva: nenhum comando apaga e-mail.

## Antes de rodar

1. Baixe o artefato `prova-espelho` do job "Proof tool (Windows)" no CI e tire o `prova-espelho.exe` do zip. Não precisa instalar nada. O repositório é público, então qualquer pessoa logada no GitHub pode baixar esse artefato. Ele não leva segredo nenhum.
2. A prova lê a configuração do app, `%APPDATA%\io.github.lubjr.triador\config.json`. O mínimo é o client ID do app no Entra:

   ```json
   { "outlook": { "client_id": "..." } }
   ```

   O formato completo está em [Como funciona a sincronização](sincronizacao.md). Para usar outro arquivo, passe `--config <arquivo>`.
3. Se o app estiver aberto, feche pelo ícone perto do relógio, em "Sair". O app e a prova não devem usar o banco ao mesmo tempo.
4. Tenha à mão o endereço da conta de teste. Ele vai em cada comando, em `--conta`, ou na variável `TRIADOR_CONTA_TESTE`. O endereço nunca entra no repositório, em issue, em PR ou em log.

## Comandos

Todos levam `--conta <endereço da conta de teste>`.

- `prova-espelho login`: abre o navegador para entrar. Se a conta que entrou não for a informada, o login é descartado.
- `prova-espelho organizar`: faz a primeira organização da Caixa de Entrada, com os e-mails dos últimos 30 dias (ou os dias de `first_organization_days`). Mostra o progresso. Para pausar, digite `P` e aperte Enter: a organização para depois da página em andamento. Nas versões do M2 todo e-mail fica na Caixa de Entrada.
- `prova-espelho retomar`: continua a primeira organização pausada.
- `prova-espelho sincronizar`: roda uma rodada, como o app: lê as mudanças de cada pasta acompanhada e depois a fila de movimentos. Precisa da primeira organização começada. Com ela pausada, a rodada lê os e-mails novos da Caixa de Entrada, e os mais antigos esperam a organização seguir.
- `prova-espelho relatorio`: compara cada pasta acompanhada, nos dias da primeira organização. Para cada pasta mostra três números: quantos e-mails o banco tem, quantos o Outlook conta (`$count`) e quantos uma primeira leitura de mudanças, do começo, traz como novos. Diz "confere" quando os três batem. Mostra também o progresso da primeira organização e os movimentos pendentes na fila. Não muda nada, nem no banco nem no Outlook.
- `prova-espelho limpar`: apaga deste computador o banco, a chave do banco e o login guardado, depois de você digitar `sim`. É o que o desconectar do app vai fazer. Nada muda no Outlook.

Com qualquer conta que não seja a de teste, a ferramenta para sem fazer nada. Sem login, ela diz para rodar `prova-espelho login` primeiro.

## O que fica no computador

- O banco fica em `%LOCALAPPDATA%\io.github.lubjr.triador\triador.db`, cifrado.
- A chave do banco e o login ficam no Gerenciador de Credenciais do Windows, em credenciais com `io.github.lubjr.triador` no nome.
- O `limpar` tira os três.
