# Decisões da arquitetura do MVP

- **Situação:** aceita
- **Data:** 2026-12-16
- **Quem decidiu:** arquiteto, com as aprovações do dono do produto

## Contexto

O Triador é um app de computador para Windows que organiza a caixa do Outlook de um cliente, separando o que importa de promoções e avisos com ajuda de IA. O dono do produto pediu tecnologias atuais, um app leve e nenhum servidor próprio no MVP. O Documento de Arquitetura v0.5, que fica fora do repositório com o dono do produto, define como o MVP é construído. Este ADR registra o resumo da seção 1 daquele documento, já com os ajustes das seções 14 e 15.

## Decisão

| # | Decisão | Resumo |
| --- | --- | --- |
| A1 | Linguagem do núcleo | Rust, edição 2024 |
| A2 | Interface | Tauri 2 com Svelte 5 e TypeScript: interface leve e núcleo todo em Rust. Plano B: Slint, se as metas de memória e abertura não forem cumpridas no M1 |
| A3 | Armazenamento local | SQLite criptografado (SQLCipher) com busca FTS5. O OpenSSL embutido é aceito só para o SQLCipher; o resto do app usa rustls (15 T3) |
| A4 | Acesso ao e-mail | Microsoft Graph v1.0, OAuth com PKCE, só contas Microsoft pessoais (autoridade `/consumers`), IDs imutáveis (15 T1) |
| A5 | Sincronização | Consulta delta periódica, sem webhook, com fila de operações que pode repetir sem efeito colateral |
| A6 | Segundo plano | Processo único perto do relógio, iniciado com o Windows; a janela é destruída ao fechar |
| A7 | Classificação | Triagem em camadas: segurança, listas, regras protegidas, sinais de cabeçalho, aprendizado local e, por último, IA |
| A8 | IA | Gemini 3.5 Flash-Lite pelo Vertex AI, sem uso dos dados para treino, provedor trocável. Região é configuração, com o multirregião `us` como padrão, que mantém o processamento nos EUA. O endpoint global é só o plano B, se `us` der 404, com o cache do Vertex (`cacheConfig`) desligado (15 T2, ajustada em 2026-12-21) |
| A9 | Chave da IA | No app: chave de API restrita ao Vertex AI, num projeto Google Cloud só de produção, guardada no Gerenciador de Credenciais do Windows na instalação. No CI: classificador falso; IA real só por disparo manual, em projeto de teste, com federação de identidade do GitHub (15 T2). Antes do segundo cliente: um intermediário mínimo (seção 12, em aberto) |
| A10 | Exclusão definitiva | Graph `permanentDelete`, bloqueado pelo recurso de compilação `permanent-delete`, desligado em toda versão alfa. Não existe configuração de modo teste no app (14 P4, 15 T5) |
| A11 | Leitura segura | HTML sanitizado em Rust e exibido num quadro isolado, sem scripts e sem imagens remotas |
| A12 | Distribuição | Instalador NSIS por usuário, sem certificado de código no MVP; atualização automática pelo GitHub Releases |
| A13 | Repositório | Workspace Cargo com o núcleo separado dos conectores, pronto para Gmail e Linux |

Regra de ouro herdada da RN01: em qualquer dúvida de implementação, o sistema prefere deixar passar lixo a esconder algo importante.

## Mudanças

- 2026-12-21: A8. O projeto de teste respondeu 404 para os Gemini Flash-Lite em `southamerica-east1` e `us-central1`, e o multirregião `us` respondeu. O arquiteto trocou "São Paulo ou `us-central1`, nunca o endpoint global" por `us` como padrão e o global só como plano B, com o cache desligado. O dono do produto aprovou.

## Consequências

- O domínio (`crates/core`) não depende do Tauri nem de IO, então é testado sem interface e o Linux fica mais fácil na fase 1.5.
- O Gmail entra como um novo adaptador de conector, sem mexer no domínio (RNF07).
- A versão alfa nunca apaga e-mail de vez; só a beta, compilada com o recurso, faz isso.
- As metas de memória e abertura do Tauri são medidas no M1; se falharem, o arquiteto decide o plano B.
- Trocar uma tecnologia desta tabela é decisão do arquiteto, registrada num ADR novo.

## Referências

- Documento de Arquitetura v0.5 (fora do repositório, com o dono do produto), seções 1, 1.1, 2, 4, 14 e 15.
