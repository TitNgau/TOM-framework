# TOM Framework 2.0 Public API

The Rust SDK and CLI use the same Model, Editing, Query and History authority. The local Unix IPC envelope is version 1. Existing requests retain their individual contracts. The [1.0 API reference](../1.0/api.md) documents the established operations for the original ports. This page describes the 2.0 native path and additions.

## Typical native workflow

1. Create or open a project. Call `Session::open`, or use `Session::open_with_media_policy` to set host budgets. The CLI launches the native IPC host with `tom sdk-serve SOCKET PROJECT RESOURCES OUTPUTS EXTENSIONS`.
2. Inspect `general_discover` for installed media providers, Audio and Visual backends, and the policy selected by the host. In Rust, trusted hosts use `Session::add_media_provider`, `Session::add_audio_backend` and `Session::add_visual_backend`.
3. Start `general_import` with a caller request ID and `ImportRequest`. It selects a provider, granted relative file, stream and optional channel. `general_task` reports progress. Use `general_commit` with the current Revision to publish a ready result and `save` to checkpoint it.
4. Use `general_media` for descriptors or `general_media_read` with Read access for canonical data paths. The Rust `open_media_range` entry verifies one range read. `open_media_lease` verifies and pins an opened resource once, then checks the file stamp before bounded sample or frame reads.
5. Submit a `general_action` with a scope/action pair, current Revision and an atomic array of author edits. Use `general_instance` to read the Placement and its settings. `general_undo` and `general_redo` compensate within that scope. Effective shared dependencies raise `history_conflict`.

| Task | IPC operation and principal arguments | Rust entry |
| --- | --- | --- |
| Register native media | `general_import {request, spec}` | `Session::start_media_import` |
| Finite Audio processing | `general_audio {request, plan}` or `general_use_audio {request, usage, rounding, clipping, budget}` | `start_audio_computation`, `start_registered_audio_computation` |
| Compose Visual | `general_compose {request, plan, backend?}` | `start_visual_composition`, `start_visual_composition_with_backend` |
| Poll, cancel or publish | `general_task {request}`, `general_cancel {request}`, `general_commit {request, expected}` | `media_task`, `cancel_media_task`, `commit_media_task` |
| Query or author | `general_media {key}`, `general_instance {id}`, `general_action {expected, label, edits}` | `media_object`, `instance`, `commit_scoped_action` |
| Scoped compensation | `general_undo {expected, scope}`, `general_redo {expected, scope}` | `undo_scoped_action`, `redo_scoped_action` |
| Exchange | `text_exchange_create`, native verification, `computation_export` and `computation_import` | [Text Exchange](text-exchange.md), [Computation](computation.md) |

CLI `general-export-wav` and `general-export-mkv` expose native export. Use an explicitly ordered channel layout for WAV and a matching fixed grid for MKV. [Host resources](resources.md) gives the config file and runtime limits.

IPC Editor is required for mutations and tasks. Query reads descriptors, Reader can read local canonical data. Save and commit are separate operations. Native counts such as byte limits, sample offsets and Placement generations use canonical decimal strings where the new operation specifies them. Exact native time pairs use decimal-string numerators and denominators. Existing payloads retain their field types. Runnable requests appear in the [independent clients](quickstart.md#run-the-native-media-and-resource-policy-examples).

## Updating Rust clients from 1.0

- Add an arm for `ObjectVersion::Media(Box<MediaObject>)` in exhaustive matches. Inspect its `signal` for native Audio or Visual. Logical Object kinds are still Visual, Audio and Text. `ObjectVersion::Audio` and `ObjectVersion::Visual` still describe the original representations.
- Handle `computation::Port::NativeAudio { format }` in port consumers. Native ports carry rate, sample representation and valid bits. Treat legacy normalized `AudioMonoF32` ports according to their existing rules.
- Initialize `Placement::settings` with `PlacementSettings::default()` where using a struct literal. In regular edit flows, create through `PlacementSpec` and use `Edit::SetPlacementSettings` for local parameters or a pinned Configuration. Update exhaustive Edit matches for the added variant.
- Handle `tom_core::Error::HistoryConflict` and `tom_sdk::Error::ResourceBudget { .. }` when matching SDK or Core errors. IPC distinguishes `history_conflict`, `no_history`, `timeout` and `limit`.
- Update exhaustive matches on `tom_exchange::MediaFormat` to handle `Native { interpretation }`. Read [the 1.1 supplement](text-exchange.md) before interpreting raw canonical bytes. New native computations require the v2 Computation vocabulary.

This is a major framework release. File and transport versions are independently listed in the [release notes](release-notes.md).
