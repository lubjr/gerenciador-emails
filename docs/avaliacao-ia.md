# Como rodar a avaliação da IA

O workflow "Avaliação da IA" classifica a base anonimizada de `crates/eval/fixtures` com o Gemini pelo Vertex AI e mostra os números no resumo do job. O log tem só contagens, métricas e os IDs dos casos, nunca remetente, assunto ou motivo.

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

1. No GitHub, abra Actions, escolha "Avaliação da IA" e clique em "Run workflow" na `main`.
2. Escolha o modelo e a região, e confirme.
3. Os números saem no resumo do job: duas passadas, com o filtro de segurança padrão e com o filtro só para risco alto. O resumo diz a região usada.

## Qual região escolher

`us` é o padrão, no menu e na configuração do app: o multirregião dos Estados Unidos, que mantém o processamento nos EUA. O projeto de teste alcança os Flash-Lite lá, e não em São Paulo nem em Iowa.

`global` é só o plano B, se `us` der 404 ("no region offered the model"). O endpoint global pode processar em qualquer lugar.

`southamerica-east1` e `us-central1` ficam no menu para quando o modelo estiver lá.
