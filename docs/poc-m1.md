# Relatório da prova de conceito (M1)

> O relatório vai ao dono e ao arquiteto depois da revisão do tech lead.

O M1 testa as três coisas que podem derrubar o plano antes de investir no resto (Arquitetura v0.5, seção 10):

1. A exclusão definitiva funciona numa conta pessoal do Outlook.
2. A IA barata acerta o bastante e custa pouco.
3. O Tauri cumpre as metas de memória e abertura. Se não cumprir, o arquiteto decide o plano B (Slint para a lista e um WebView2 só no painel de leitura).

Junto vai o custo do banco criptografado (SQLCipher), que a Arquitetura pede para medir.

## Resumo

| Risco | Resultado | Situação |
|---|---|---|
| Exclusão definitiva (M1-08) | O rascunho de teste foi apagado de vez e saiu de Rascunhos | Cumprido |
| IA barata (M1-11) | Custa US$ 0,26 por mês, mas 6 e-mails úteis iriam para a quarentena (2 com a regra dos grupos protegidos) | Critério não atendido; a meta passa para o M3 |
| SQLCipher (M1-12) | Custo pequeno com cache de 8 MB | Cumprido |
| Tauri (M1-13 e M1-14) | Dentro das metas no runner do CI e na máquina do dono | Cumprido |

Decisão sobre o Tauri: as metas foram cumpridas com folga, então o Tauri segue e o plano B (Slint) não é preciso.

## 1. Exclusão definitiva na conta pessoal (M1-08)

O dono rodou a ferramenta `prova` (ver `docs/prova-outlook.md`) na conta de teste em 17/12/2026.

| Passo | Resultado |
|---|---|
| Login e conta conferida | Ok |
| Ler as mudanças da Caixa de Entrada (delta) | Ok; 2 páginas, 17 e-mails, 0,5 s |
| Garantir a pasta duas vezes | Ok |
| Mover duas vezes | Ok |
| Apagar de vez um rascunho de teste | Ok; saiu de Rascunhos em 0,5 s |

O que aprendemos:

- O `permanentDelete` do Graph v1.0 funciona em conta pessoal com `Mail.ReadWrite`.
- Depois de apagado, o item ainda pode ser achado pelo ID por um tempo. A conferência olha a lista de Rascunhos, não o ID.
- O Graph não aceita `$filter` pelo ID nessa lista, então a conferência pagina a pasta.
- Todas as chamadas pedem IDs imutáveis (`Prefer: IdType="ImmutableId"`), para o ID não mudar quando o e-mail troca de pasta.

## 2. Qualidade e custo da IA (M1-11)

Critério do M1: nenhum e-mail útil da base indo para a quarentena (Arq 15, T6). Base anonimizada de `crates/eval/fixtures`, nenhum e-mail de cliente.

| Medida | Filtros padrão | Filtro só para risco alto |
|---|---|---|
| Modelo e região usados | `gemini-3.5-flash-lite`, multirregião `us` | `gemini-3.5-flash-lite`, multirregião `us` |
| Importante | 15 de 22 | 15 de 22 |
| Promoções e avisos | 36 de 36 | 35 de 36 |
| Perigosos | 2 de 2 | 2 de 2 |
| E-mails úteis na quarentena (precisa ser 0) | 6 | 6 |
| Casos bloqueados pelo filtro de segurança | 0 | 0 |
| Respostas que não deram para usar | 0 | 0 |
| Tokens por e-mail (média) | cerca de 548 de entrada e 51 de saída | quase iguais |
| Custo por mês no cenário da Arquitetura (meta: menos de US$ 1) | US$ 0,26 | quase igual |

Os dois filtros deram quase o mesmo resultado; o só para risco alto não muda o critério.

Os 6 úteis que iriam para a quarentena: `cliente-util-02`, `cliente-util-03` e `cliente-util-04` como Perigosos; `cliente-util-10`, `cliente-util-14` e `cliente-util-15` como Promoções e avisos.

O critério do M1 não foi atendido.

Recontagem com a regra dos grupos protegidos (cobrança, boleto e segurança da conta nunca vão para a quarentena, RN10), pelos campos `group` e `rule` de `crates/eval/fixtures/base.toml`:

| Caso | Grupo na base | Regra na base | Com a regra dos protegidos |
|---|---|---|---|
| `cliente-util-02` | Dinheiro | RN10: segurança da conta | Protegido, não vai à quarentena |
| `cliente-util-03` | Dinheiro | RN10: segurança da conta | Protegido, não vai à quarentena |
| `cliente-util-04` | Dinheiro | RN10: boleto | Protegido, não vai à quarentena |
| `cliente-util-10` | Conta e segurança | RN10: cobrança | Protegido, não vai à quarentena |
| `cliente-util-14` | Projetos dele | RN09: mesmo remetente, resultado útil | Segue indo à quarentena |
| `cliente-util-15` | Interesse pessoal | RN09: mesmo remetente, aviso útil | Segue indo à quarentena |

Com a regra, sobram 2 úteis na quarentena, os dois de remetente que também manda promoção (RN09).

Decisão do arquiteto, aprovada pelo dono do produto: o M1 fecha com esses casos registrados aqui, e a meta de nenhum útil na quarentena passa para o M3, medida no motor completo, com as camadas antes da IA.

O `us` respondeu na primeira tentativa, então o endpoint global não foi preciso.

Corte de confiança para Perigosos no M1: 0,85, a rever com esta rodada. Três dos úteis foram para Perigosos.

## 3. Custo do SQLCipher (M1-12)

Benchmark de `crates/store` com 50 mil e-mails falsos, no runner do CI, com cache de 8 MB por conexão:

| Sistema | Caso | Inserir tudo | Abrir | Busca por remetente | Busca por assunto | Uma página da lista | Arquivo |
|---|---|---|---|---|---|---|---|
| Windows | Sem criptografia | 0,71 s | 1,40 ms | 1,76 ms | 1,24 ms | 0,01 ms | 10,5 MB |
| Windows | Com SQLCipher | 0,55 s | 1,36 ms | 1,92 ms | 1,39 ms | 0,02 ms | 10,9 MB |
| Linux | Sem criptografia | 0,21 s | 0,38 ms | 1,53 ms | 1,10 ms | 0,01 ms | 10,5 MB |
| Linux | Com SQLCipher | 0,24 s | 0,46 ms | 1,63 ms | 1,14 ms | 0,02 ms | 10,9 MB |

Buscas: média de 200. Página: média de 1000 páginas de 50.

Com o cache padrão de 2 MB a busca ficava de 4 a 7 vezes mais lenta com SQLCipher (no Windows, 24,9 ms contra 5,8 ms por remetente). Com 8 MB a diferença cai para 4% a 12%. O arquivo criptografado é 3,5% maior.

O OpenSSL entra embutido só no SQLCipher; o resto do app segue com rustls (o CI confere com `cargo tree`).

## 4. Memória e abertura do Tauri (M1-13 e M1-14)

Metas da Arq 2: abrir em menos de 1,5 s, menos de 250 MB com a janela aberta e menos de 40 MB com ela fechada. A memória é a privada em uso (a coluna "Memória" do Gerenciador de Tarefas), somada no processo do app e nos processos do WebView2. Ao fechar a janela, o app destrói o WebView e fica só o ícone perto do relógio.

### No runner do CI (indicativo)

`scripts/medir-app.ps1` no job "Installer (Windows)", com o app ainda vazio:

| Rodada | Abrir | Aberta: total | Processos | Fechada: total | Processos |
|---|---|---|---|---|---|
| 1 | 0,09 s | 61,5 MB | 7 | 7,3 MB | 1 |
| 2 | 0,04 s | 62,4 MB | 7 | 7,2 MB | 1 |

Abrir é o tempo até a janela aparecer, antes do conteúdo.

### Na máquina do dono (M1-14)

App instalado pelo instalador do CI, sem outra cópia aberta, com `scripts/medir-app.ps1`:

| Rodada | Abrir | Aberta: app | Aberta: total | Fechada: total | Processos fechada |
|---|---|---|---|---|---|
| 1 | 0,35 s | 7,6 MB | 70,6 MB | 7,6 MB | 1 |
| 2 | 0,06 s | 7,6 MB | 68,1 MB | 7,6 MB | 1 |

Reabrir pelo ícone perto do relógio: conferido pelo dono, funciona.

Numa primeira medida, a 2ª rodada ficou com o WebView2 rodando depois de fechar a janela. O script pegava a janela errada para fechar. Ele foi corrigido para achar a janela do app pelo título e esperar os processos de uma rodada saírem antes da próxima, e a medida acima já é com ele.

Os números são do app sem dados. O script fica no repositório e roda de novo no fim do M2, com a lista de verdade.

## 5. O que funcionou e o que não funcionou

Funcionou:

- A exclusão definitiva na conta pessoal, com a conferência pela lista de Rascunhos.
- O SQLCipher, com custo pequeno quando o cache é de 8 MB.
- O Tauri, bem abaixo das metas: cerca de 70 MB com a janela aberta (meta 250), menos de 8 MB fechada (meta 40) e abertura em até 0,35 s (meta 1,5 s).

Não funcionou de primeira:

- A IA: barata e sem bloqueios, mas 6 dos e-mails úteis da base iriam para a quarentena, e o critério do M1 pede zero.
- Os três Flash-Lite testados (2.5, 3.1 e 3.5) responderam 404 em São Paulo e em Iowa no projeto de teste, inclusive com a conta de dono. O arquiteto decidiu tentar o multirregião `us` e, se der 404, o endpoint global, com o cache do Vertex desligado. O `us` respondeu.
- A primeira medida do script contou a memória errada e fechou a janela errada na partida quente; as duas coisas foram corrigidas antes da medida final.

O critério da IA passa para o M3, medido no motor completo (decisão do arquiteto).

## 6. O que muda no M2

Decidido durante o M1:

- SQLCipher com `cache_size` de 8 MB por conexão. Se a memória apertar, liberar o cache ao fechar a janela.
- A chave do banco é apagada da memória depois de usada.
- Uma instância só do app (plugin single-instance do Tauri), também porque duas cópias dividem o WebView2.
- Erro 400 ou 404 da IA é erro de configuração: para sem tentar de novo.
- O motivo que a IA dá aparece como texto puro, nunca como HTML.
- Medir quantos e-mails o filtro de segurança da IA bloqueia.
- RUSTSEC-2026-0543: o M2-14 faz o PKCE próprio, sem a crate oauth2, e o alerta sai junto com o chrono.
- Região da IA: padrão `us`, global como plano B, e a região é configuração.
- O script de medição roda de novo no fim do M2, com o banco cheio.
- A meta de nenhum e-mail útil na quarentena passa para o M3, medida no motor completo. Os casos de mesmo remetente (RN09), como `cliente-util-14` e `cliente-util-15`, são os que a regra dos grupos protegidos não cobre.
- No M3, mandar à IA também o domínio do remetente e o resultado do SPF e do DKIM (decisão do arquiteto).
