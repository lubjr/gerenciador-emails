# Relatório da prova de conceito (M1)

> Rascunho. As partes marcadas "A preencher" esperam o M1-14 (medidas na máquina do dono) e a primeira rodada da avaliação da IA (M1-11). O relatório vai ao dono e ao arquiteto depois da revisão do tech lead.

O M1 testa as três coisas que podem derrubar o plano antes de investir no resto (Arquitetura v0.5, seção 10):

1. A exclusão definitiva funciona numa conta pessoal do Outlook.
2. A IA barata acerta o bastante e custa pouco.
3. O Tauri cumpre as metas de memória e abertura. Se não cumprir, o arquiteto decide o plano B (Slint para a lista e um WebView2 só no painel de leitura).

Junto vai o custo do banco criptografado (SQLCipher), que a Arquitetura pede para medir.

## Resumo

| Risco | Resultado | Situação |
|---|---|---|
| Exclusão definitiva (M1-08) | O rascunho de teste foi apagado de vez e saiu de Rascunhos | Cumprido |
| IA barata (M1-11) | A preencher | Esperando a primeira rodada |
| SQLCipher (M1-12) | Custo pequeno com cache de 8 MB | Cumprido |
| Tauri (M1-13 e M1-14) | Dentro das metas no runner do CI | Falta a máquina do dono |

Decisão sobre o Tauri: A preencher, com o M1-14.

## 1. Exclusão definitiva na conta pessoal (M1-08)

O dono rodou a ferramenta `prova` (ver `docs/prova-outlook.md`) na conta de teste.

| Passo | Resultado |
|---|---|
| Login e conta conferida | A preencher |
| Ler as mudanças da Caixa de Entrada (delta) | A preencher |
| Garantir a pasta duas vezes | A preencher |
| Mover duas vezes | A preencher |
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
| Modelo e região usados | A preencher | A preencher |
| Acerto geral | A preencher | A preencher |
| E-mails úteis na quarentena (precisa ser 0) | A preencher | A preencher |
| Casos bloqueados pelo filtro de segurança | A preencher | A preencher |
| Tokens por e-mail (média) | A preencher | A preencher |
| Custo por mês com 100 e-mails por dia (meta: menos de US$ 1) | A preencher | A preencher |

Acerto por categoria: A preencher.

Corte de confiança para Perigosos no M1: 0,85, a rever com esta rodada.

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

| Rodada | Abrir | Aberta: total | Fechada: total |
|---|---|---|---|
| 1 | A preencher | A preencher | A preencher |
| 2 | A preencher | A preencher | A preencher |
| 3 | A preencher | A preencher | A preencher |

Reabrir pelo ícone perto do relógio: A preencher.

Os números são do app sem dados. O script fica no repositório e roda de novo no fim do M2, com a lista de verdade.

## 5. O que funcionou e o que não funcionou

A preencher depois do M1-14 e da avaliação da IA.

## 6. O que muda no M2

Já decidido pelo tech lead durante o M1:

- SQLCipher com `cache_size` de 8 MB por conexão. Se a memória apertar, liberar o cache ao fechar a janela.
- A chave do banco é apagada da memória depois de usada.
- Uma instância só do app (plugin single-instance do Tauri).
- Erro 400 ou 404 da IA é erro de configuração: para sem tentar de novo.
- O motivo que a IA dá aparece como texto puro, nunca como HTML.
- Medir quantos e-mails o filtro de segurança da IA bloqueia.
- Rever o alerta RUSTSEC-2026-0543 (chrono, que vem pelo oauth2).

A preencher com o que sair do M1-14 e da avaliação da IA.
