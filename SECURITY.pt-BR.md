# Política de Segurança

[English](https://github.com/yanlvl99/memleash/blob/main/SECURITY.md)

## Versões suportadas

O `memleash` está em desenvolvimento ativo pré-`1.0`. Correções de segurança são aplicadas apenas na branch `main` e na versão mais recente (quando publicada).

| Versão | Suportada |
| --- | --- |
| `main` (atual) | Sim |

## Escopo

O `memleash` chama diretamente APIs de processo e memória do Windows (`OpenProcess`, `ReadProcessMemory` no PEB remoto, `SetProcessWorkingSetSizeEx`, `EmptyWorkingSet`, DWM e COM/WASAPI). Relatos relevantes incluem:

- Falhas de segurança de memória (*soundness*) ou *undefined behavior* em blocos `unsafe` (FFI, casts de ponteiro, ciclo de vida de handles, invariantes de `Send`/`Sync`).
- Bypass ou *race conditions* na verificação contra reutilização de PID (`creation_time` em `ProcessId`) que permitam modificar um processo não intencional.
- Corrupção de memória ou crashes provocados por leitura de memória de processos remotos (como a leitura de `command_line` via PEB).

Fora de escopo: fronteiras de privilégio do próprio Windows (o `memleash` roda com o token do usuário atual e não eleva privilégios).

## Como reportar uma vulnerabilidade

Não abra issue nem pull request público para vulnerabilidades de segurança.

Reporte em privado pelo [GitHub Private Vulnerability Reporting](https://github.com/yanlvl99/memleash/security/advisories/new) (**Security → Advisories → Report a vulnerability**).

Inclua no relato:

- Crate/arquivo afetado e commit ou versão.
- Passos para reproduzir ou um caso de teste mínimo em Rust.
- Impacto e, se souber, sugestão de correção.
