# Como rodar a prova do Outlook

A ferramenta `prova.exe` testa o conector do Outlook numa conta de teste: login, leitura das mudanças, pasta, mover e apagar de vez. Ela mostra só contagens, tempos e se cada passo deu certo. Nunca mostra assunto, remetente ou corpo, e não grava log.

É o único binário com a exclusão definitiva ligada. O app nunca tem essa função nas versões alfa.

## Antes de rodar

1. Baixe o artefato `prova` do job "Proof tool (Windows)" no CI e tire o `prova.exe` do zip. Não precisa instalar nada. O repositório é público, então qualquer pessoa logada no GitHub pode baixar esse artefato: ele não é um binário interno e não leva segredo nenhum.
2. Na pasta onde vai rodar, crie `local-data/outlook.json` com o client ID do app no Entra:

   ```json
   { "client_id": "..." }
   ```

   A pasta `local-data/` fica fora do Git. Para usar outro arquivo, passe `--config <arquivo>`.
3. Tenha à mão o endereço da conta de teste. Ele vai em cada comando, em `--conta`, ou na variável `TRIADOR_CONTA_TESTE`. O endereço nunca entra no repositório, em issue, em PR ou em log.

## Comandos

Todos levam `--conta <endereço da conta de teste>`.

- `prova login`: abre o navegador para entrar. Se a conta que entrou não for a informada, o login é descartado.
- `prova whoami`: confere se a conta conectada é a de teste.
- `prova delta`: lê as mudanças da Caixa de Entrada até o fim e conta.
- `prova pasta`: garante a pasta "Triador teste" duas vezes. A segunda chamada tem de achar a mesma pasta.
- `prova mover`: cria um rascunho de teste e manda mover para "Triador teste" duas vezes. A segunda chamada não move nada.
- `prova apagar-rascunho`: cria um rascunho de teste, apaga esse rascunho de vez e confere que ele saiu de Rascunhos. Só apaga o rascunho que acabou de criar. Depois de apagado, o item ainda pode ser achado pelo ID por um tempo, então a conferência olha a lista de Rascunhos, e não o ID. O Outlook pode levar alguns segundos para tirar o rascunho da lista, então a conferência olha de novo depois de 1, 2, 4, 8 e 15 segundos (30 segundos no total) e a linha diz quanto tempo o rascunho levou para sumir.
- `prova relatorio`: roda delta, pasta, mover e apagar-rascunho e mostra uma linha por passo.

Com qualquer conta que não seja a de teste, a ferramenta para sem fazer nada. Sem login, ela diz para rodar `prova login` primeiro.

## O que fica na conta de teste

- Cada `mover` deixa um rascunho de teste na pasta "Triador teste", e o `relatorio` também, porque roda o `mover`. Para limpar à mão: no Outlook, abra a pasta "Triador teste", selecione os rascunhos de teste e apague. Eles vão para Itens Excluídos; esvazie essa pasta se quiser que sumam de vez. A pasta "Triador teste" pode ficar, porque a próxima prova usa a mesma.
- Se o `apagar-rascunho` falhar no meio, o rascunho de teste que ele criou fica em Rascunhos. Pode apagar à mão.
- O login fica guardado no Gerenciador de Credenciais do Windows. Para tirar, apague a credencial que tem `io.github.lubjr.triador` no nome.
