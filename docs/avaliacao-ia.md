# Como rodar a avaliação da IA

O workflow "Avaliação da IA" roda o motor inteiro (camadas 1 a 6) sobre a base anonimizada de `crates/eval/fixtures`, com o Gemini pelo Vertex AI, e mostra os números no resumo do job (M3-11). O log tem só contagens, métricas, os IDs dos casos e as expressões do `patterns.txt`, nunca remetente, assunto ou motivo.

Em todo PR, o job "Triage eval" do CI roda o mesmo motor com a IA falsa, que responde sempre Vale uma olhada, e reprova se:

- um caso de pagamento, segurança da conta ou código (RN10, RN11) não chegar a Importante;
- um e-mail útil (fora dos casos em dúvida) for para a quarentena;
- um golpe com dois sinais técnicos não chegar a Perigosos, ou um golpe com algum sinal técnico cair em Importante ou em Promoções e avisos.

Para rodar na sua máquina: `cargo run -p triador-eval -- --ia-falsa`.

## A base

- `base.toml`: os 61 casos curtos (os 51 do cliente, anonimizados, e 10 nossos), cada um com nome e endereço do remetente, assunto e, às vezes, o começo do texto.
- `emails/`: os e-mails completos escritos por nós, um arquivo por e-mail, com o nome do arquivo igual ao ID. Cada um tem remetente, assunto, cabeçalhos (`Authentication-Results`, `List-Unsubscribe`, `Precedence`), corpo em HTML ou texto, o grupo, a categoria esperada e a regra.

Grupos dos e-mails completos: `golpe`, `cobranca`, `promocao-pagamento`, `codigo`, `aviso-golpe` e `mesmo-remetente`, com pelo menos 3 em cada.

Todo endereço, link e domínio de cabeçalho termina em `.example`, que nunca aponta para um site real. O carregador recusa a base se algum não terminar. IPs só das faixas de documentação (`192.0.2.0/24`, `198.51.100.0/24`, `203.0.113.0/24`).

O começo do texto de um e-mail completo é o texto puro do corpo, lido como o app lê (`triador_core::facts`): sem scripts, estilos e comentários.

Para um e-mail completo, a IA recebe o mesmo que no app (M3-10): o nome e o endereço do remetente, o domínio, o resultado do SPF e do DKIM, o assunto e um trecho de até 1.500 caracteres do texto, sem a assinatura, sem o histórico citado (linhas com `>`, "Em ... escreveu:", "On ... wrote:", "Original Message") e com os números de 6 dígitos ou mais trocados por `[número]`. Um caso curto vai só com remetente, assunto e começo do texto.

## Antes de rodar (uma vez, no projeto `triador-teste`)

1. APIs ligadas: Vertex AI (`aiplatform.googleapis.com`), IAM Credentials (`iamcredentials.googleapis.com`) e Security Token Service (`sts.googleapis.com`). Sem as duas últimas, a autenticação do job falha.

   ```sh
   gcloud services enable aiplatform.googleapis.com iamcredentials.googleapis.com sts.googleapis.com --project triador-teste
   ```

2. Federação de identidade do GitHub com o provedor e a conta de serviço `triador-ci` que estão no `.github/workflows/eval.yml`. Ela aceita só este repositório na `main`. A conta de serviço tem `roles/aiplatform.user` e a federação pode agir como ela (`roles/iam.workloadIdentityUser`). Nunca chave JSON.
3. Cache do Vertex desligado no projeto (`cacheConfig` com `disableCache: true`). Ele é obrigatório para rodar no endpoint global.

## Rodar

O workflow roda sozinho a cada push na `main` que mude `crates/core`, `crates/ai` ou `crates/eval` (a base está lá), na região `us`. Para rodar à mão:

1. No GitHub, abra Actions, escolha "Avaliação da IA" e clique em "Run workflow" na `main`.
2. Escolha a região e confirme.
3. Os números saem no resumo do job, um relatório por passada:
   - `gemini-3.5-flash-lite`, o padrão do app;
   - `gemini-2.5-flash-lite`, a outra opção do app. O projeto de teste não tem esse modelo na `us`, então a passada tenta a `us` e cai para o `global`, o plano B aprovado; o relatório diz a região usada. Se falhar, o passo não reprova o job nem pula os seguintes;
   - `gemini-3.5-flash`, só como referência: não é opção do app (Arq 7.2). Se a região não tiver esse modelo, o passo falha sem reprovar o job;
   - `gemini-3.5-flash-lite` com o filtro de segurança só para risco alto, para comparar os bloqueios.

Cada relatório traz as três metas da Arq 9.1 com e sem os casos em dúvida, a trava do CI, a camada que decidiu cada caso, quantos chegaram à IA, os inúteis protegidos por engano pela camada 3 (com a expressão do `patterns.txt`), os casos cujo sinal de marketing veio só de "off" ou "%", os bloqueios do filtro de segurança, o tempo médio por chamada e o custo por mês no cenário da Arq 7.1 (100 e-mails por dia), com a parte que chega à IA medida na base e com os 30% da arquitetura.

Preço do `gemini-3.5-flash`, só para a referência: US$ 1,50 por milhão de entrada e US$ 9,00 por milhão de saída (anúncio do Google, maio de 2026).

## Qual região escolher

`us` é o padrão, no menu e na configuração do app: o multirregião dos Estados Unidos, que mantém o processamento nos EUA. O projeto de teste alcança os Flash-Lite lá, e não em São Paulo nem em Iowa.

`global` é só o plano B, se `us` der 404 ("no region offered the model"). O endpoint global pode processar em qualquer lugar.

`southamerica-east1` e `us-central1` ficam no menu para quando o modelo estiver lá.
