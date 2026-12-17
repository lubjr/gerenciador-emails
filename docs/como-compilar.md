# Como compilar

Precisa do [rustup](https://rustup.rs). O arquivo `rust-toolchain.toml` escolhe a versão estável do Rust sozinho.

```sh
cargo build --workspace
cargo test --workspace
```

## Estrutura

- `crates/`: o núcleo em Rust (domínio, conectores, IA, banco, sincronização e avaliação).
- `app/`: a casca do Tauri.
- `local-data/`: dados locais de teste. A pasta é ignorada pelo Git e nada dela vai para o repositório.
