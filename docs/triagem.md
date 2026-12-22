# Triagem

Como o motor decide a categoria de cada e-mail. O código fica em `crates/core/src/triage.rs`, sem rede, disco nem relógio.

## Camadas

O e-mail passa pelas camadas nesta ordem. A primeira que decide encerra a triagem; as outras só deixam sinais para as seguintes e para a IA.

| Ordem | Camada | Card que preenche |
|---|---|---|
| 1 | Segurança | M3-05 |
| 2 | Listas fixas | M3-06 |
| 3 | Assuntos protegidos e códigos | M3-07 |
| 4 | Sinais de cabeçalho (nunca decide) | M3-08 |
| 5 | Regras locais | M3-09 |
| 6 | IA | M3-10 |

Hoje as camadas 1 a 5 estão vazias, então todo e-mail chega à IA.

Um sinal é uma frase curta escrita pelo app, nunca texto do e-mail. Ele pode ter uma marca:

- **Importância:** o e-mail não vai para Promoções e avisos.
- **Protegido:** assunto da RN10, como cobrança. Conta também como importância e o e-mail nunca vai para a quarentena.
- **Sinal técnico de golpe:** da camada 1, como SPF reprovado.

## Regras sobre a resposta da IA

| A IA disse | Vai para | Quando |
|---|---|---|
| Perigosos | Perigosos | com sinal técnico de golpe, mesmo com "sempre importante" ou assunto protegido (RN03, Arq 6.2) |
| Perigosos | Perigosos | com confiança de pelo menos o corte e nenhum assunto protegido |
| Perigosos | Vale uma olhada | nos outros casos (RN01, RN10) |
| Promoções e avisos | Promoções e avisos | com confiança de pelo menos o corte e nenhum sinal de importância (RN01) |
| Promoções e avisos | Vale uma olhada | nos outros casos (RN01, RN10) |
| Importante | Importante | sempre |
| Vale uma olhada | Vale uma olhada | sempre |

Resposta que não deu para usar (bloqueada, cortada, fora do esquema ou com confiança fora de 0 a 1) vai para Vale uma olhada.

## Cortes

Os dois cortes ficam na configuração, cada um entre 0,5 e 1. Sem valor, valem 0,85.

```json
{ "promotions": 0.85, "danger": 0.85 }
```
