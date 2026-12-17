# Guia de contribuição

Este guia vale para todo card. Um PR que quebra uma regra daqui volta para ajuste antes de qualquer revisão de código.

As referências como "Arq 5.1" apontam para o Documento de Arquitetura v0.5, e as como "RF01" e "RN08" para o Documento de Requisitos. Os dois ficam fora do repositório, com o dono do produto. As decisões principais estão resumidas em [docs/adr](docs/adr/).

## Idioma

- Código, nomes de crates, branches e mensagens de commit: inglês. Os tipos do Conventional Commits, as crates e o ecossistema Rust já são em inglês, e assim cada linha fica numa língua só.
- Descrição de PR, textos da interface e documentos para o dono do produto: português do Brasil (RNF10).

## Commits

- Formato Conventional Commits 1.0: `tipo(escopo): descrição`.
- Tipos: `feat`, `fix`, `refactor`, `perf`, `test`, `docs`, `build`, `ci`, `chore`.
- Escopos: o nome da crate ou área: `core`, `connector-api`, `connector-outlook`, `ai`, `store`, `sync`, `eval`, `app`, `ui`, `ci`, `docs`.
- Descrição: imperativo, minúsculo, sem ponto final, até 72 caracteres, dizendo o que muda. Ex.: `feat(connector-outlook): send immutable id header on every request`.
- Proibido no assunto: qualquer número, inclusive o ID do card, o número do PR ou de issue e números de versão, e nomes genéricos (update, fix, wip, ajustes, changes, final). O card é ligado pela descrição do PR, nunca pelo commit. Atualização de dependência diz o que muda sem número: `build(app): update tauri to latest stable`.
- Exceção: os PRs do Dependabot mantêm a versão no título e no commit, porque o Dependabot não deixa tirar. Todo o resto continua sem número.
- Corpo (quando a mudança não é óbvia): o porquê, em frases. Mudança que quebra compatibilidade leva `!` e o rodapé `BREAKING CHANGE:`.
- Um commit, uma ideia. Nada de commit misturando formatação com lógica.

## Branches e PRs

- Branch: `tipo/marco-assunto`, curto e em inglês. Ex.: `feat/m0-ci`, `feat/m1-graph-delta`, `fix/m1-retry-after`.
- Issue e PR em rascunho desde o início: cada card vira uma issue, criada pelo dev com o modelo de card e o rótulo do marco. O título da issue é o título do card, e o ID do card vai no corpo. Ao começar o card, o dev cria o branch, faz o primeiro push e abre na hora um PR em rascunho com `Closes #<issue>` no corpo, e só tira de rascunho quando estiver pronto para revisão. É assim que o Tech Lead acompanha o andamento. O dev nunca mexe no quadro: as automações dele movem os itens.
- Um PR por card, pequeno (meta: menos de 400 linhas alteradas, sem contar lockfiles). Card grande demais volta ao Tech Lead para ser dividido.
- Título do PR no mesmo formato do commit e sem número; o número do PR já aparece na página do GitHub.
- Descrição do PR em português, pelo [modelo do repositório](.github/pull_request_template.md): Card (`Closes #<issue>`), Antes, Depois, Como, Como testei e Fora do escopo.
- Merge: só "Rebase and merge", com histórico linear. Assim cada commit entra na main com a mensagem exatamente como foi escrita, e o GitHub não acrescenta o número do PR ao título (o que acontece no squash). Por isso, antes de pedir revisão, o dev junta os commits de ajuste no commit certo e deixa no branch só commits limpos, cada um passando no CI.
- Revisão: o Tech Lead revisa todo PR, inclusive a mensagem de cada commit. O dev não faz merge do próprio PR sem a aprovação dele ou do dono do produto.
- Nunca reescrever o histórico da main, nem dar push direto nela.

## CI verde é obrigatório

Todo PR passa por:

- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`
- `cargo test --workspace` em Linux e em Windows
- Front-end: `npm ci`, svelte-check, Prettier e os testes do Vitest
- `cargo deny check` (licenças, vulnerabilidades conhecidas e crates duplicadas)
- Build do instalador NSIS em runner Windows

Sem CI verde não há revisão. Teste não é desligado nem marcado como ignorado para passar; se um teste está errado, o PR explica e corrige.

## Testes

- Regra de negócio tem teste, sempre. Cada RN da seção 9 dos requisitos ganha pelo menos um teste com o ID no nome, ex.: `rn01_low_confidence_goes_to_worth_a_look`.
- Domínio sem IO: a crate `core` não acessa rede, disco nem relógio direto; usa as portas da Arq 3. Isso mantém os testes rápidos e determinísticos.
- Graph e IA em testes: servidor falso (wiremock) e classificador falso, nunca a conta real nem o Gemini real. O CI nunca chama a IA de verdade. Chamadas reais só nas ferramentas de prova de conceito e no eval, rodadas à parte.
- Bug corrigido traz o teste que falhava antes da correção.
- Trava de exclusão: qualquer código perto de `permanentDelete` tem teste provando que, sem o recurso de compilação `permanent-delete` liberado, nenhum caminho apaga de vez (Arq 5.6, 14 P4 e 15 T5).

## Segredos e dados

- Nenhum segredo no repositório, nem em exemplo, teste ou histórico. Chaves ficam no Gerenciador de Credenciais do Windows (keyring) ou nos segredos do GitHub Actions.
- O client ID do Entra não é segredo, mas fica em arquivo de configuração, não no meio do código.
- O repositório é público, então nenhum dado do cliente entra nele, nem em issue, PR ou log do CI: nem remetente ou assunto real, nem e-mail da caixa de teste, nem print. Fixtures usam e-mails inventados, e a base de exemplos do eval entra anonimizada.
- Dados locais (relatórios da ferramenta de prova, exportações, qualquer coisa real) ficam na pasta `local-data/`, que está no `.gitignore`. Nada dela vai para commit.
- Se um segredo vazar num commit, avise o Tech Lead na hora; o dono do produto gira a chave. Apagar o commit não basta.

## Dependências

- Sempre a versão estável mais recente, conferida em crates.io ou npm no dia (Arq 1.1). Nada de versão alfa, beta ou release candidate.
- `Cargo.lock` e `package-lock.json` entram no repositório.
- Dependência nova só com motivo na descrição do PR. Preferir as já decididas na Arq 1.1; trocar uma delas é decisão do arquiteto.
- O Dependabot abre PRs semanais, às segundas, para cargo, npm e GitHub Actions; o dev trata como card normal.
- Licenças liberadas, origem das crates e o que barra o PR ficam no `deny.toml`. Uma licença fora da lista precisa do tech lead.

## Logs

- `tracing` em todo o projeto; `println!` só em ferramentas de linha de comando.
- Nunca registrar conteúdo de e-mail, assunto, endereço, token ou trecho enviado à IA (RNF13). Use os IDs internos e contagens.
- Campos sensíveis passam pelo tipo `Sensitive` (`triador_core::sensitive::Sensitive`), que imprime `[redacted]` no lugar do valor, com `{}` ou `{:?}`. O valor só sai por `expose()` ou `into_inner()`, nunca num log.
- Os logs ficam na pasta de logs do app (no Windows, `%LOCALAPPDATA%\io.github.lubjr.triador\logs`), um arquivo por dia (`triador.AAAA-MM-DD.log`), e só os 7 mais recentes ficam no disco.
- Um pânico vai para o log com arquivo, linha, coluna e thread, sem a mensagem.

## Código Rust e front-end

- Rust edição 2024. Sem `unwrap()` ou `expect()` fora de testes e de pontos de inicialização comentados; erros com `thiserror` nas bibliotecas.
- Sem `unsafe`, salvo justificativa aprovada pelo Tech Lead. O workspace proíbe `unsafe` por padrão.
- A interface só exibe: regra de negócio fica no Rust (Arq 2 e 3). O Svelte conversa com o núcleo só por comandos do Tauri.
- Permissões do Tauri no mínimo necessário, com política de conteúdo (CSP) rígida e sem plugins de shell ou sistema de arquivos sem motivo.
- Textos da interface seguem o protótipo v5 e a RN05 (nunca "incerteza") e a RN06 (nunca prometer 100%).

## Definition of Done

Vale para todo card:

- Critério de aceite do card cumprido e mostrado no PR (saída de comando, print ou relatório).
- CI verde em Linux e Windows.
- Testes novos para toda regra ou correção; nenhum teste desligado.
- Cada commit e o título do PR no padrão Conventional Commits, sem nenhum número no título (nem ID de card, nem número de PR) e sem nome genérico; commits de ajuste já juntados antes do merge. Só os PRs do Dependabot podem ter a versão no título e no commit.
- Issue do card criada e PR em rascunho ligado a ela desde o primeiro push, com `Closes #<issue>` no corpo; o PR só sai de rascunho quando fica pronto para revisão.
- Sem segredo e sem dado do cliente no repositório, em issue, PR ou log (nem e-mail real, nem print); dados locais só em `local-data/`.
- Dependências novas justificadas e na versão estável mais recente.
- Documentação atualizada quando muda comportamento (README, `docs/` ou ADR).
- Revisado e aprovado pelo Tech Lead e integrado; a issue fecha sozinha pelo `Closes` e o quadro leva o card para Feito.
