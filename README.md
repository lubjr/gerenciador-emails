# Triador Inteligente de E-mail

Aplicativo de computador para Windows que organiza a caixa do Outlook, separando o que importa de promoções e avisos com ajuda de IA.

## Status

Em desenvolvimento, versão alfa.

## Stack

Rust, Tauri 2 + Svelte 5, SQLite, Microsoft Graph e Vertex AI (Gemini).

## Estrutura

- `crates/`: o núcleo em Rust (domínio, conectores, IA, banco, sincronização e avaliação).
- `app/`: a casca do Tauri.
- `local-data/`: dados locais de teste. A pasta é ignorada pelo Git e nada dela vai para o repositório.

## Como compilar

Precisa do [rustup](https://rustup.rs). O arquivo `rust-toolchain.toml` escolhe a versão estável do Rust sozinho.

```sh
cargo build --workspace
cargo test --workspace
```

## Documentação

A documentação técnica vai ficar na pasta `docs/`, que ainda será criada.
