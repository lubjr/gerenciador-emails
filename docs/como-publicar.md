# Como publicar uma versão

Uma tag `v` mais a versão (por exemplo, `v0.0.1`) dispara o workflow `Release`. Ele gera o instalador do Windows e cria um rascunho de release no GitHub com o instalador anexado. Nada fica público até alguém publicar o rascunho.

1. Num PR, suba a versão em `[workspace.package]` do `Cargo.toml` da raiz. O app e o nome do instalador usam essa versão.
2. Depois do merge, crie a tag no commit da `main` e envie:

   ```sh
   git tag v0.0.2
   git push origin v0.0.2
   ```

3. Em Actions, acompanhe o job "Draft release (Windows)". Se a tag não bater com a versão do `Cargo.toml`, o job para logo no começo e diz qual tag usar.
4. Em Releases, confira o rascunho: o instalador `Triador_<versão>_x64-setup.exe` e as notas geradas pelos PRs. Publicar é com o dono do produto.

A assinatura das atualizações automáticas entra no M7.
