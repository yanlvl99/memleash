# Contribuindo com o memleash

[English](https://github.com/yanlvl99/memleash/blob/main/CONTRIBUTING.md)

## Reportando bugs e sugerindo melhorias

Você não precisa escrever código para contribuir:

- **Bugs:** abra um [Bug Report](https://github.com/yanlvl99/memleash/issues/new?template=bug_report.md) informando sua versão do Windows, aplicativo alvo e passos para reproduzir.
- **Sugestões:** abra uma [Feature Request](https://github.com/yanlvl99/memleash/issues/new?template=feature_request.md).
- **Segurança:** não abra issue pública; siga [SECURITY.pt-BR.md](https://github.com/yanlvl99/memleash/blob/main/SECURITY.pt-BR.md).

## Contribuindo com código

### Requisitos

- Windows 10 ou Windows 11 (x64 ou ARM64).
- Toolchain estável do [Rust](https://www.rust-lang.org/pt-BR/) via [rustup](https://rustup.rs/) com suporte à [Edition 2024](https://doc.rust-lang.org/edition-guide/rust-2024/).
- [Git](https://git-scm.com/).

### Fluxo de trabalho

Este repositório segue o [GitHub Flow](https://docs.github.com/pt/get-started/using-github/github-flow):

1. Faça um [fork](https://docs.github.com/pt/pull-requests/collaborating-with-pull-requests/working-with-forks/fork-a-repo) de [yanlvl99/memleash](https://github.com/yanlvl99/memleash) no GitHub e clone o seu fork:

   ```powershell
   git clone https://github.com/<seu-usuario>/memleash.git
   cd memleash
   ```

2. Crie uma branch a partir da `main` seguindo o [Conventional Branch](https://conventional-branch.github.io/) (`feat/`, `fix/`, `test/`, `docs/`, `refactor/`, `chore/`, `ci/`):

   ```powershell
   git checkout -b feat/descricao-curta
   ```

3. Se quiser testar contra um aplicativo aberto, rode os exemplos:

   ```powershell
   cargo run --example inspect
   cargo run --example cap_cycle -- chrome.exe
   ```

   *(Obs.: o teste real de WASAPI em `memleash-win32` precisa de um dispositivo de reprodução de áudio ativo na máquina.)*

4. Faça push da sua branch para o fork e abra um pull request mirando a `main`, preenchendo o template do PR.

### Antes de abrir um pull request

Rode os mesmos checks exigidos pelo CI:

```powershell
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
$env:RUSTDOCFLAGS="-D warnings"; cargo doc --workspace --no-deps --locked
```

Mantenha cada PR focado em uma única mudança. Para refatorações maiores ou quebras de API pública, abra uma [issue](https://github.com/yanlvl99/memleash/issues) antes para alinhar o desenho.

### Padrões de código

- **Código `unsafe`:** mantenha blocos `unsafe` isolados em `memleash-win32` sempre que possível. Todo novo bloco `unsafe` ou `unsafe impl` precisa explicar suas invariantes em um comentário `// SAFETY:` e vir acompanhado de testes.
- **Cabeçalho de licença:** todo novo arquivo `.rs` deve começar com `// SPDX-License-Identifier: MPL-2.0` ([especificação SPDX](https://spdx.dev/learn/handling-license-info/)).
- **Documentação:** documente novos itens públicos com [rustdoc](https://doc.rust-lang.org/rustdoc/) (`///`), incluindo `# Errors` em funções falíveis e `# Panics` onde houver `assert!`/panic. Adicione links para a documentação oficial da [Microsoft Learn](https://learn.microsoft.com/pt-br/windows/win32/) ao citar comportamentos ou constantes específicas de Win32/DWM/WASAPI.
- **Commits:** use [Conventional Commits](https://www.conventionalcommits.org/pt-br/) (`feat:`, `fix:`, `test:`, `docs:`, `refactor:`, `chore:`, `ci:`).

## Licenciamento

Ao enviar uma contribuição para este repositório, você concorda que seu código será licenciado sob [MPL-2.0](https://github.com/yanlvl99/memleash/blob/main/LICENSE).

## Código de conduta

A participação neste repositório segue o [CÓDIGO DE CONDUTA](https://github.com/yanlvl99/memleash/blob/main/CODE_OF_CONDUCT.pt-BR.md).
