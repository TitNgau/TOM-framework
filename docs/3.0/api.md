# TOM Framework 3.0 public API and migration

| Contract | Current version |
| --- | --- |
| Framework, workspace crates, CLI binaries | 3.0.0 |
| `tom.project` | Writes 1.3 for ordinary snapshots and 1.4 when original bindings or streaming configurations are present. Reads 1.1–1.4. |
| Local Unix IPC envelope | 1 |
| Production IPC discovery | `tom.production/1` |
| Reference production configuration schema | `tom.production.program.1` |
| `.tom` Text Exchange | Writes 1.0 or 1.1 according to representation. Reads both. |
| `.tomc` Computation Resource | Writes 1 or 2 according to vocabulary. Reads both. |

## Rust migration from v2.0.0

- Add an arm for `tom_core::ObjectVersion::Original(Box<tom_core::original::OriginalMedia>)`. Match its `OriginalSignal::{Audio,Visual}` for representation-specific handling. Existing kind and key accessors cover the new variant. A range reader for a canonical resource and a range reader for a verified original have distinct setup requirements.
- Handle `tom_local::Error::OriginalSourceChanged`, also carried through `tom_sdk::Error::Local`. Stop using the old file handle and review or rebind against the approved original evidence. IPC callers can use the `identity` code. Existing object and error variants retain their spelling.
- Existing project open/create methods remain available. `ProjectPolicy` and the explicit policy variants of the constructors let hosts size snapshot and text resource budgets. `commit_checked` can validate the candidate before committing. New Core query methods expose original metadata, visual extent and production-media presence.
- New public modules include `tom_core::original`, `tom_media::production`, and `tom_sdk::{production,production_preview,production_program}`. Core adds versioned streaming definitions. Local storage exposes bindings and index access. Media exposes verified readers, audio range/preview, frame indexing and the structured execution graph. The SDK adds resource-aware tasks, permissioned readers, versioned programs and extensible streaming execution. The low-level `tom-media-process` crate provides Unix descriptor and child-process primitives for adapters.
- Existing ordinary snapshots and exchange resources can be opened in 3.0 within their earlier contract. A 2.0 reader rejects snapshot 1.4. Keep a backup while testing downgrade compatibility. Production programs have their own export/import path with explicit original bindings. `.tom` and `.tomc` remain independent of that schema.

## CLI and IPC

Check `tom --version`, then launch `tom sdk-serve SOCKET PROJECT RESOURCES OUTPUTS EXTENSIONS` for Unix IPC. Define the Editor, Reader and Observer tokens in the host environment. Request `production_discover` to read the production interface ID, worker availability, programs and host policy before enabling features. The existing envelope, authentication and legacy operations remain available. Production methods use the individual numeric types in the examples and contract. For example `production_time_frame` takes a rational integer pair, while frame ordinals and sample window offsets in range requests are decimal strings. `general_action` uses decimal strings in its time coordinates and audio sample ranges.

| Workflow | IPC | SDK or public adapter |
| --- | --- | --- |
| Register, reopen, verify source | `production_bind`, `production_task`, `production_commit`, `production_check_original`, `production_rebind` | `Session::start_original`, `verify_original`, `start_original_rebind` |
| Read index and source range | `production_time_frame`, `production_frame`, `production_frame_scan`, `production_audio_range` | `open_original_video`, `VerifiedReader::index/read_interval`, `read_original_audio` |
| Edit and checkpoint | `general_action`, `general_instance`, `general_undo`, `general_redo`, `save` | Scoped actions in the SDK, paged projection and bulk edits for larger requests |
| Preview and derive | `production_preview_open`, `production_preview_rendered`, `production_preview_control/take/close` | `Session::prepare_preview`, FFmpeg proxy generation and `DerivativeCache` |
| Save and execute processing | `production_save_program`, `production_program`, `production_run_program`, `production_export_program`, `production_import_program` | `StreamExecutor`, `Session::set_stream_executor` |
| Export and publish | `production_export`, `production_task`, `production_cancel`, `production_commit`, `production_adopt_output` | `start_stream_export`, `adopt_prepared_output`, `commit_production`, public rolling timeline adapter |

Use the current revision and a unique request ID for writes. Task readiness signals staged data. Gate publication with `production_commit`. See the [production contract](../production-media/public-contract.md), [v2 operations carried forward](../2.0/api.md), [IPC envelope](../1.0/api.md), [Text Exchange](../2.0/text-exchange.md) and [Computation exchange](../2.0/computation.md).
