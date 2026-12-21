# Como compilar

Precisa do [rustup](https://rustup.rs). O arquivo `rust-toolchain.toml` escolhe a versão estável do Rust sozinho.

```sh
cargo build --workspace
cargo test --workspace
```

No Linux, a casca do Tauri pede algumas bibliotecas do sistema. No Ubuntu e no Debian:

```sh
sudo apt-get install libwebkit2gtk-4.1-dev libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev
```

No Windows, precisa do WebView2, que já vem no Windows 10 e no 11.

## Front-end

Precisa do Node.js na versão LTS. Os comandos rodam dentro de `ui/`:

```sh
npm ci          # instala as dependências do package-lock.json
npm run check   # svelte-check e TypeScript
npm run lint    # Prettier (npm run format corrige)
npm test        # Vitest
npm run build   # gera os arquivos estáticos em ui/dist
```

Para conferir licenças e vulnerabilidades como o CI faz, instale o [cargo-deny](https://github.com/EmbarkStudios/cargo-deny) e rode na raiz:

```sh
cargo deny --all-features check
```

## App e instalador

Para abrir o app em modo de desenvolvimento, deixe o `npm run dev` rodando em `ui/` e, em outro terminal, na raiz:

```sh
cargo run -p triador-app
```

Para gerar o instalador do Windows, primeiro rode `npm ci` e `npm run build` em `ui/` e depois, na raiz:

```sh
./ui/node_modules/.bin/tauri build
```

O instalador sai em `target/release/bundle/nsis/`, com o nome `Triador_<versão>_x64-setup.exe`. Ele instala só para o usuário, sem pedir administrador. O CI gera o mesmo instalador em todo PR, no job "Installer (Windows)", e deixa o arquivo como artefato da execução.

O ícone em `app/icons/` é provisório.

Ao fechar a janela, o app destrói a janela e o WebView e continua só com o ícone perto do relógio. Clicar no ícone abre a janela de novo; "Sair" no menu do ícone encerra o app.

Para medir o app no Windows (tempo até a janela e memória privada em uso, do app e somada com o WebView2, com a janela aberta e fechada), depois do `tauri build`:

```powershell
./scripts/medir-app.ps1 -Exe target/release/triador-app.exe
```

Antes de rodar, feche pelo "Sair" qualquer cópia aberta do app (o instalador abre uma no fim): o script recusa rodar com outra cópia aberta, porque ela divide o WebView2 com a medida.

O CI roda o mesmo script no job "Installer (Windows)" e deixa a tabela no artefato `medidas-app`.

## Estrutura

- `crates/`: o núcleo em Rust (domínio, conectores, IA, banco, sincronização e avaliação).
- `app/`: a casca do Tauri.
- `ui/`: a interface em Svelte 5 com TypeScript e Vite.
- `local-data/`: dados locais de teste. A pasta é ignorada pelo Git e nada dela vai para o repositório.
