# Como rodar a avaliação da IA

O workflow "Avaliação da IA" classifica a base anonimizada de `crates/eval/fixtures` com o Gemini pelo Vertex AI e mostra os números no resumo do job. O log tem só contagens, métricas e os IDs dos casos, nunca remetente, assunto ou motivo.

## Antes de rodar (uma vez, no projeto `triador-teste`)

1. APIs ligadas: Vertex AI (`aiplatform.googleapis.com`), IAM Credentials (`iamcredentials.googleapis.com`) e Security Token Service (`sts.googleapis.com`). Sem as duas últimas, a autenticação do job falha.

   ```sh
   gcloud services enable aiplatform.googleapis.com iamcredentials.googleapis.com sts.googleapis.com --project triador-teste
   ```

2. Federação de identidade do GitHub com o provedor e a conta de serviço `triador-ci` que estão no `.github/workflows/eval.yml`. Ela aceita só este repositório na `main`. A conta de serviço tem `roles/aiplatform.user` e a federação pode agir como ela (`roles/iam.workloadIdentityUser`). Nunca chave JSON.
3. Cache do Vertex desligado no projeto (`cacheConfig` com `disableCache: true`).

## Rodar

1. No GitHub, abra Actions, escolha "Avaliação da IA" e clique em "Run workflow" na `main`.
2. Escolha o modelo e confirme.
3. Os números saem no resumo do job: duas passadas, com o filtro de segurança padrão e com o filtro só para risco alto.
