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

As camadas 1 a 5 já estão prontas (abaixo).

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

## Camada 3: assuntos protegidos e códigos

As expressões ficam em `crates/core/src/triage/patterns.txt`, para o PO revisar sem ler código. Elas valem sem diferença de acento e de maiúsculas, como palavra inteira, no assunto ou nos primeiros 400 caracteres do texto. São frases curtas e não palavras soltas: "boleto" sozinho pegaria "5% no boleto", e "fatura do" pegaria "parcele na fatura do cartão". Cada frase passa pela pergunta "ela aparece inteira numa promoção?".

A seção "não protege" lista trechos de promoção que contêm uma frase protegida, como "garanta seus ingressos" e "sem cobrança de". O trecho é tirado do texto antes da comparação: "Garanta seus ingressos do show" não é protegido, e "Seus ingressos do show seguem anexos" continua.

- **Dinheiro:** boleto, fatura, cobrança, nota fiscal, pagamento feito ou pendente, PIX recebido ou enviado, ingressos comprados, invoice, receipt, payment, alerta de custo. Decide Importante e nunca vai para a quarentena (RN10).
- **Conta:** uma ação na conta da pessoa: senha alterada, novo acesso, conta ou cartão vinculado, domínio vencendo. Palavras de alerta soltas, como golpe ou fraude, não contam, então o aviso genérico de golpe mandado como campanha não é protegido (D21). Decide Importante e nunca vai para a quarentena.
- **Código:** código de acesso ou de verificação. Decide Importante e marca o e-mail como código, que sai da caixa algumas horas depois (RN11, M3-14). "Código de confirmação" não entra, porque também é o de uma reserva. Um código vem antes de dinheiro: a RN10 deixa os códigos para a RN11.

Promoção que só cita a forma de pagamento ("10% no PIX") não é protegida.

Nada é protegido quando a camada 1 decidiu Perigosos. Com um sinal técnico de golpe da camada 1, a camada 3 também não decide: só dá o sinal dela e a IA decide, com as regras abaixo. Assim o boleto falso em nome de um banco conhecido nunca vai para Importante.

"Sempre tirar da caixa" pergunta à camada 3 antes de decidir. Um código também conta, para ficar à vista enquanto vale.

O mesmo arquivo guarda as frases de pedido de dados da camada 1, os domínios de e-mail público das listas e as palavras da camada 4.

## Camada 4: sinais de cabeçalho

A camada nunca decide, porque o mesmo remetente manda e-mail útil e inútil (RN09). Ela só deixa sinais simples para as regras e para a IA:

- link de descadastro (List-Unsubscribe);
- Precedence com bulk ou list. Sem o cabeçalho, ou com ele vazio, não há sinal: os e-mails espelhados antes de o cabeçalho ser guardado não têm, e isso não quer dizer que sejam pessoais;
- remetente que não recebe resposta, como noreply ou naoresponda, na parte do endereço antes do @;
- palavras de marketing no assunto, como desconto, oferta, cupom, black friday, newsletter, sale, off e %.

As palavras ficam nas seções "marketing" e "sem resposta" do `patterns.txt`.

## Camada 5: regras locais

Uma regra local é o endereço do remetente, um padrão de assunto e a categoria que a pessoa escolheu (RN04). O padrão é o assunto em minúsculas, sem acento, números, nomes de mês, pontuação nem "Re:" ou "Fwd:" na frente: "Sua fatura de dezembro: R$ 210,00" e "Re: Sua fatura de janeiro: R$ 198,40" têm o mesmo padrão.

- Um e-mail do mesmo endereço com o mesmo padrão vai para a categoria da regra, sem chamar a IA.
- O mesmo remetente com outro padrão não é pego (RN09).
- As camadas 1 e 3 vêm antes: Perigosos da camada 1 e assunto protegido decidem antes da regra (RN03, RN10).
- Com sinal técnico de golpe, a regra só decide se disser Perigosos; senão dá um sinal e a IA decide. Uma regra de Promoções e avisos também não decide quando há sinal de importância.

Quem escreve as regras é o M6, com os pesos da Arq 6.4. No M3 a tabela fica vazia e os testes põem as regras à mão.

## Camada 6: o que vai para a IA

A IA recebe o remetente (nome e endereço), o domínio do remetente, o resultado do SPF e do DKIM (aprovado, reprovado ou sem resultado), o assunto, um trecho do texto e os sinais das camadas 1 a 5, como frases do app (Arq 7.4).

O trecho tem até 1.500 caracteres e sai do texto puro, sem:

- a assinatura: a partir de `--`, "Enviado do meu...", "Sent from my..." ou de um fecho sozinho na linha depois do texto, como "Atenciosamente" ou "Abraços";
- o histórico citado: linhas com `>`, e tudo a partir de "Em ... escreveu:", "On ... wrote:", "Original Message" ou "Mensagem original";
- números longos: 6 dígitos ou mais, mesmo separados por ponto, traço ou espaço (CPF, CNPJ, cartão, conta, telefone, código), viram `[número]`.

O motivo que a IA devolve é mostrado como texto puro, nunca como HTML.

## Regras sobre a resposta da IA

| A IA disse | Vai para | Quando |
|---|---|---|
| Perigosos | Perigosos | com sinal técnico de golpe, mesmo com "sempre importante" ou assunto protegido (RN03, Arq 6.2) |
| Perigosos | Perigosos | com confiança de pelo menos o corte e nenhum assunto protegido |
| Perigosos | Vale uma olhada | nos outros casos (RN01, RN10) |
| Promoções e avisos | Promoções e avisos | com confiança de pelo menos o corte, nenhum sinal de importância (RN01) e nenhum sinal técnico de golpe |
| Promoções e avisos | Vale uma olhada | nos outros casos (RN01, RN10) |
| Importante | Importante | sem sinal técnico de golpe |
| Importante | Vale uma olhada | com sinal técnico de golpe (boleto falso, Arq 6.2) |
| Vale uma olhada | Vale uma olhada | sempre |

Resposta que não deu para usar (bloqueada, cortada, fora do esquema ou com confiança fora de 0 a 1) vai para Vale uma olhada.

## Cortes

Os dois cortes ficam na configuração, cada um entre 0,5 e 1. Sem valor, valem 0,85.

```json
{ "promotions": 0.85, "danger": 0.85 }
```
