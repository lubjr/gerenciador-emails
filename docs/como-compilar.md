# Como compilar

Precisa do [rustup](https://rustup.rs). O arquivo `rust-toolchain.toml` escolhe a versão estável do Rust sozinho.

```sh
cargo build --workspace
cargo test --workspace
```

## Front-end

Precisa do Node.js na versão LTS. Os comandos rodam dentro de `ui/`:

```sh
npm ci          # instala as dependências do package-lock.json
npm run check   # svelte-check e TypeScript
npm run lint    # Prettier (npm run format corrige)
npm test        # Vitest
npm run build   # gera os arquivos estáticos em ui/dist
```

## Estrutura

- `crates/`: o núcleo em Rust (domínio, conectores, IA, banco, sincronização e avaliação).
- `app/`: a casca do Tauri.
- `ui/`: a interface em Svelte 5 com TypeScript e Vite.
- `local-data/`: dados locais de teste. A pasta é ignorada pelo Git e nada dela vai para o repositório.
