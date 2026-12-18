# memleash

[English](https://github.com/yanlvl99/memleash/blob/main/README.md) · [Documentação da API](https://yanlvl99.github.io/memleash/)

Controle limites de [working set de processos](https://learn.microsoft.com/pt-br/windows/win32/procthread/process-working-set) no Windows usando Rust.

O `memleash` encontra os processos de um aplicativo em execução, classifica cada filho pelas flags da linha de comando ou por sessões de áudio [WASAPI](https://learn.microsoft.com/pt-br/windows/win32/coreaudio/wasapi) ativas, identifica o estado da janela (primeiro plano, segundo plano, minimizada ou na bandeja) e aplica, esvazia ou libera limites de *working set* validando o timestamp de criação contra reutilização de PID.

> Apenas Windows 10/11. Requer Rust com Edition 2024.

## Uso

Adicione o `memleash` via git (ainda não publicado no crates.io):

```toml
[dependencies]
memleash = { git = "https://github.com/yanlvl99/memleash" }
```

Exemplo com o `Chrome.exe`: faz o scan, aplica limite + trim quando não estiver em primeiro plano e devolve aos limites *soft* padrão do Windows (50 / 345 páginas conforme [`SetProcessWorkingSetSizeEx`](https://learn.microsoft.com/pt-br/windows/win32/api/memoryapi/nf-memoryapi-setprocessworkingsetsizeex)):

```rust
use memleash::{AppProfile, WindowState, scan};

fn main() -> memleash::Result<()> {
    let profile = AppProfile::chromium("Chrome.exe");
    let snap = scan(&profile)?;

    if snap.window_state != WindowState::Foreground {
        let report = snap.cap_all(true);
        println!(
            "capped={}, skipped={}, failed={}",
            report.succeeded,
            report.skipped,
            report.failures.len()
        );

        // Restaura os limites soft padrão do Windows
        let released = snap.release_all();
        println!(
            "released={}, failed={}",
            released.succeeded,
            released.failures.len()
        );
    }

    Ok(())
}
```

Para limitar um processo com mínimo e máximo hard de working set, em vez de só limitar o teto, chame `set_working_set_limits(id, min_mb, max_mb)` com valores escolhidos pelo chamador (`min_mb == max_mb` trava num tamanho específico; o teto efetivo é então `min_mb` mais 16 páginas, porque o Windows exige uma folga fluida entre limites hard) e depois `release(id)` para voltar aos limites soft padrão. O mínimo hard protege contra o gerenciador de memória aparando sob pressão e o máximo hard limita o crescimento, mas um `empty_working_set(id)` explícito continua esvaziando o working set independente do piso — para liberar memória e depois limitar, trime antes e aplique os limites depois. Aplicar os limites não traz página de volta: um working set já abaixo de `min_mb` continua abaixo até o processo tocar páginas de novo. Mínimos são alocados por ordem de chegada, então aplicar o mesmo piso em todos os processos de um role multiplica a reserva. São limites do working set, não a faixa de cap permitida no `RoleConfig`.

`inspect(id)` reporta working set, page faults e tempo de CPU, além de private working set e commit privado (`private_working_set_mb`, `private_mb`) quando o Windows os fornece — eles são `None` em builds do Windows sem suporte a `PROCESS_MEMORY_COUNTERS_EX2` (antes da atualização cumulativa de setembro de 2023 do Windows 10/11 22H2), sem derrubar o resto da inspeção.

A descoberta reporta a própria completude: `scan()` conta os processos correspondentes que não conseguiu ler (saíram durante a varredura ou negaram acesso) em `AppSnapshot::skipped_processes`, e `find_by_name()` devolve a mesma contagem em `ProcessDiscovery::skipped`. Zero significa enumeração completa; lista vazia com contagem maior que zero significa que o app pode estar rodando mas ilegível, enquanto os dois zerados significam que ele não está rodando. Falha de snapshot ou de enumeração é erro, não resultado vazio.

Para apps fora do padrão Chromium, monte um perfil próprio com [`AppProfile::builder`](https://yanlvl99.github.io/memleash/memleash/struct.AppProfile.html#method.builder) ([`MatchRule`](https://yanlvl99.github.io/memleash/memleash/enum.MatchRule.html), [`SubLabelRule`](https://yanlvl99.github.io/memleash/memleash/enum.SubLabelRule.html), [`RoleConfig`](https://yanlvl99.github.io/memleash/memleash/struct.RoleConfig.html)) ou use [`AppProfile::single`](https://yanlvl99.github.io/memleash/memleash/struct.AppProfile.html#method.single) para apps de processo único.

## Crates do workspace

| Crate | O que faz |
| --- | --- |
| [`memleash`](https://yanlvl99.github.io/memleash/memleash/index.html) | Re-exporta `memleash-win32` e `memleash-profiles`; adiciona [`scan()`](https://yanlvl99.github.io/memleash/memleash/fn.scan.html), [`AppSnapshot`](https://yanlvl99.github.io/memleash/memleash/struct.AppSnapshot.html) e ações em lote (`cap_all`, `empty_all`, `release_all`). |
| [`memleash-win32`](https://yanlvl99.github.io/memleash/memleash_win32/index.html) | Chamadas Win32/WDK/COM: `cap`, `set_working_set_limits`, `empty_working_set`, `release`, `inspect`, `command_line`, `find_by_name`, `window_state`, `active_audio_pids`, `system_memory`, [`MemoryWatcher`](https://yanlvl99.github.io/memleash/memleash/struct.MemoryWatcher.html). |
| [`memleash-profiles`](https://yanlvl99.github.io/memleash/memleash_profiles/index.html) | Classificação por role, sub-identidades por flag (`Renderer:#6`, `Utility:network`) e presets de [`AppProfile`](https://yanlvl99.github.io/memleash/memleash/struct.AppProfile.html). Sem dependência de Win32. |

## Exemplos

```powershell
cargo run --example inspect
cargo run --example inspect -- Chrome.exe
cargo run --example cap_cycle -- Chrome.exe
```

## Contribuição e Segurança

- Veja [CONTRIBUTING.pt-BR.md](https://github.com/yanlvl99/memleash/blob/main/CONTRIBUTING.pt-BR.md) para relatar bugs, fluxo de trabalho e padrões de código.
- Reporte vulnerabilidades de segurança em privado seguindo [SECURITY.pt-BR.md](https://github.com/yanlvl99/memleash/blob/main/SECURITY.pt-BR.md).
- A participação segue [CODE_OF_CONDUCT.pt-BR.md](https://github.com/yanlvl99/memleash/blob/main/CODE_OF_CONDUCT.pt-BR.md).

## Licença

Licenciado sob [MPL-2.0](https://github.com/yanlvl99/memleash/blob/main/LICENSE).

---

Feito com amor e carinho ♥
