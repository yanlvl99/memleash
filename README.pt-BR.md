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

Para piso e teto hard num processo, [`set_working_set_limits(id, min_mb, max_mb)`](https://yanlvl99.github.io/memleash/memleash/fn.set_working_set_limits.html) trava os dois — `min_mb == max_mb` trava num tamanho só (o teto vira `min_mb` mais 16 páginas). [`pin_working_set(id, limit_mb, trim_first)`](https://yanlvl99.github.io/memleash/memleash/fn.pin_working_set.html) faz a sequência inteira — trima antes (trim explícito esvazia independente do piso), trava depois, com fallback só-teto se o pin falhar com erro Win32. [`release`](https://yanlvl99.github.io/memleash/memleash/fn.release.html) restaura o padrão.

[`inspect`](https://yanlvl99.github.io/memleash/memleash/fn.inspect.html) também reporta private working set e commit privado, `None` em builds do Windows sem suporte a `PROCESS_MEMORY_COUNTERS_EX2`. A descoberta conta correspondentes ilegíveis em [`AppSnapshot::skipped_processes`](https://yanlvl99.github.io/memleash/memleash/struct.AppSnapshot.html#structfield.skipped_processes) / [`ProcessDiscovery::skipped`](https://yanlvl99.github.io/memleash/memleash/struct.ProcessDiscovery.html#structfield.skipped); falha de enumeração é erro, não resultado vazio.

Para apps fora do padrão Chromium, monte um perfil próprio com [`AppProfile::builder`](https://yanlvl99.github.io/memleash/memleash/struct.AppProfile.html#method.builder) ([`MatchRule`](https://yanlvl99.github.io/memleash/memleash/enum.MatchRule.html), [`SubLabelRule`](https://yanlvl99.github.io/memleash/memleash/enum.SubLabelRule.html), [`RoleConfig`](https://yanlvl99.github.io/memleash/memleash/struct.RoleConfig.html)) ou use [`AppProfile::single`](https://yanlvl99.github.io/memleash/memleash/struct.AppProfile.html#method.single) para apps de processo único. Se quem chama é dono da política de limites, [`classification_only()`](https://yanlvl99.github.io/memleash/memleash/struct.AppProfile.html#method.classification_only) mantém os roles do preset sem os limites dele.

## Crates do workspace

| Crate | O que faz |
| --- | --- |
| [`memleash`](https://yanlvl99.github.io/memleash/memleash/index.html) | Re-exporta `memleash-win32` e `memleash-profiles`; adiciona [`scan()`](https://yanlvl99.github.io/memleash/memleash/fn.scan.html), [`AppSnapshot`](https://yanlvl99.github.io/memleash/memleash/struct.AppSnapshot.html) e ações em lote ([`cap_all`](https://yanlvl99.github.io/memleash/memleash/struct.AppSnapshot.html#method.cap_all), [`empty_all`](https://yanlvl99.github.io/memleash/memleash/struct.AppSnapshot.html#method.empty_all), [`release_all`](https://yanlvl99.github.io/memleash/memleash/struct.AppSnapshot.html#method.release_all)). |
| [`memleash-win32`](https://yanlvl99.github.io/memleash/memleash_win32/index.html) | Chamadas Win32/WDK/COM: [`cap`](https://yanlvl99.github.io/memleash/memleash/fn.cap.html), [`set_working_set_limits`](https://yanlvl99.github.io/memleash/memleash/fn.set_working_set_limits.html), [`pin_working_set`](https://yanlvl99.github.io/memleash/memleash/fn.pin_working_set.html), [`empty_working_set`](https://yanlvl99.github.io/memleash/memleash/fn.empty_working_set.html), [`release`](https://yanlvl99.github.io/memleash/memleash/fn.release.html), [`inspect`](https://yanlvl99.github.io/memleash/memleash/fn.inspect.html), [`command_line`](https://yanlvl99.github.io/memleash/memleash/fn.command_line.html), [`image_path`](https://yanlvl99.github.io/memleash/memleash/fn.image_path.html), [`terminate`](https://yanlvl99.github.io/memleash/memleash/fn.terminate.html), [`find_by_name`](https://yanlvl99.github.io/memleash/memleash/fn.find_by_name.html), [`window_state`](https://yanlvl99.github.io/memleash/memleash/fn.window_state.html), [`active_audio_pids`](https://yanlvl99.github.io/memleash/memleash/fn.active_audio_pids.html), [`system_memory`](https://yanlvl99.github.io/memleash/memleash/fn.system_memory.html), [`MemoryWatcher`](https://yanlvl99.github.io/memleash/memleash/struct.MemoryWatcher.html). |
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
