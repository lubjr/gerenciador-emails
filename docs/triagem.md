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

As camadas 1 e 2 já estão prontas (abaixo); as camadas 3 a 5 ainda estão vazias.

Um sinal é uma frase curta escrita pelo app, nunca texto do e-mail. Ele pode ter uma marca:

- **Importância:** o e-mail não vai para Promoções e avisos.
- **Protegido:** assunto da RN10, como cobrança. Conta também como importância e o e-mail nunca vai para a quarentena.
- **Sinal técnico de golpe:** da camada 1, como SPF reprovado.

## Camada 1: sinais de golpe

Os sinais, em ordem:

1. Autenticação reprovada que um encaminhamento não explica: DMARC reprovado, ou SPF reprovado sem DKIM aprovado. E-mail encaminhado reprova SPF e passa DKIM e DMARC, e isso não é sinal.
2. Remetente que se passa por um conhecido: nome de exibição igual ou quase igual ao de um conhecido, ou com a marca dele, vindo de outro domínio; ou um domínio conhecido com autenticação reprovada. Neste último caso a falha conta uma vez só, como imitação.
3. Domínio parecido com um conhecido: a marca de um conhecido como parte do domínio, ou o nome a uma letra dela, contando número no lugar de letra, letra acentuada e letra de outro alfabeto (inclusive em Punycode).
4. Link enganoso: o texto mostra o domínio de um conhecido ou de uma marca conhecida, ou o e-mail pede login ou dados, e o destino é outro domínio registrável. Newsletter que mostra o próprio domínio, aprovado no DKIM ou no DMARC, e leva a um rastreador de cliques não conta.
5. Pedido de senha, dados de cartão, código ou login, que só conta junto com outro sinal.

Cada sinal vem de uma evidência própria, para um fato só nunca valer dois.

Com dois sinais, a camada decide Perigosos, com motivo que começa por "Possível golpe" (RN06). Com um, ele segue como sinal técnico para as outras camadas e para a IA.

Conhecidos são os remetentes das listas e os que já mandaram e-mail aprovado no SPF e no DKIM e classificado como Importante. Quem monta essa lista é o app; a core só compara.

## Camada 2: listas fixas

- **Sempre importante:** decide Importante. Se a camada 1 deu sinal técnico de golpe, a lista não decide: dá um sinal de importância e a IA decide com as regras abaixo, então Perigosos ainda vence (RN03). Um remetente da lista com autenticação reprovada já chega com o sinal de remetente imitado da camada 1.
- **Sempre tirar da caixa:** decide Promoções e avisos, mas só se o e-mail não tem assunto protegido (a camada 3 responde, RN10 e D36) nem sinal técnico de golpe. Senão, dá um sinal simples e segue.
- Um endereço numa lista vence o domínio dele na outra. Um domínio pega todos os endereços dele e dos subdomínios.
- Domínio de e-mail público (gmail.com, outlook.com, uol.com.br e afins) só entra como endereço, senão o "sempre importante" de um amigo valeria para todo mundo.
- Os remetentes das duas listas entram nos conhecidos da camada 1.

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
