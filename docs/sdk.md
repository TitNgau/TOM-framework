# Public SDK

## Choose a public entry point

- **Rust application**. Use [tom-sdk](../crates/tom-sdk/) together with Core types and [Project](../crates/tom-local/src/store.rs) where saved state is needed. Construct an authority with `Project::create`, `create_compact` or `open`; pass it and existing resource, output and extension roots to `Session::open`. Use `Session::call(Access, &request)` for the same logical operations as the local protocol. The caller of the in-process API is responsible for its authorization policy. For finite data paths, `tom_media::Ffmpeg`, `Provider`, and `render` also work directly.
- **Local Python application**. Use the [standard-library client](../tools/tom-sdk.py) with a separately running CLI service. The [two user-facing examples](examples.md) demonstrate a private socket, independently generated role tokens, clean shutdown, and a real response from the Rust service.
- **Native continuous pipeline**. Use the [standalone Rust computation](../extensions/continuous-difference/src/main.rs) as a working example. Cargo path dependencies are used in this candidate.

## Local protocol

Initialize a Project, then start `tom sdk-serve SOCKET PROJECT RESOURCES OUTPUTS EXTENSIONS`. Each existing root limits the corresponding resource, output, or executable selection. Keep the socket's parent private to the current user. Generate distinct `TOM_SDK_EDITOR`, `TOM_SDK_READER`, and `TOM_SDK_OBSERVER` values with at least 16 characters. The command-line caller takes the selected credential from `TOM_SDK_TOKEN`. Use `tom sdk-call SOCKET` with the request on stdin, or call `call(socket_path, token, request)` in the Python client.

Each request uses one Unix connection and a bounded (4 MiB) LF-terminated UTF-8 JSON line. The envelope has `protocol: "1"`, `token`, and `request`. The response has either `ok: true` with `result` or `ok: false` with `code` and `error`. Observer access is query-only and excludes unapproved media reads. Reader can query, read, and invoke supported operations. Editor is required for mutation, binding, registration, publishing files, or service stop. Authorization is checked again for the operation. This protocol is intended for trusted local use.

## Authority and media operations

| Operation | Request and behavior |
|---|---|
| `revision`, `query` | Read authority revision and selected versioned records. Query kinds include object, use, description, prompt, text_anchor and relations. |
| `inspect`, `attach`, `rebind` | Supply resource-root-relative `file`, member such as `{"stream":0,"channel":0}` (Visual uses a null channel), and a local `key` such as `["input",1]` for binding. Attach/rebind require `expected` and check concrete content and interpretation. |
| `edit`, `undo`, `redo`, `save` | Submit explicit edits at `expected`, using the public [Edit variants](../crates/tom-core/src/editing.rs). Undo/redo also take `expected`; save writes the current checkpoint. A stale revision is a conflict. A reopened authority has a new writer session. |
| `project_prompt` | Supply the relation ID, Prompt key, use ID, and precision. A verified Mapping can project the source overlap into the use's target time. `project_description` covers the compatible legacy description path. |
| `samples`, `render` | Read a bounded decoded sample range or render a finite composition. Render takes a relative output file, rational end, rate, fps, dimensions and explicit layers. Audio entries are `[use_id, gain_milli]`; Visual entries are `[use_id,x,y]`. Consult the [executed edit example](../examples/content-driven-editing.py). |
| `discover`, `register`, `read_extension`, `run` | Discover supported and registered capability versions. An editor explicitly registers an executable below the extension root. Dispatch and output validation use that capability contract. |
| `intelligence`, `assess_analysis`, `compute`, `verify_computation` | Explicit use of external analysis or supported mechanical computation. Analysis can consume bounded verified media or supplied PCM and return segment coverage and provenance. Evaluation, validation, and state changes have separate calls. |
| `preview_exchange`, `import_exchange`, `export_exchange`, `write_exchange` | Pass a document and explicit version for v2. Preview is read-only. Commit requires a matching revision and any explicit, verified media bindings. The [exchange example](../examples/reuse-description.py) runs both processes. |

Core time values serialize as rational pairs. Media samples, frames, time intervals, text unit indices and precision remain separate. The exchange profiles have their own canonical decimal strings and half-open interval representations.

## Continuous execution and device control

Import `tom_sdk::continuous`. Plan a format and an explicit media capacity, then call `launch` or use `media_layout` and the explicit `launch_with_block_budget` for a larger block. The returned Run provides Control, completion and a post-join Report. Stop can end input and drain. Cancel requests early termination. A timed or cancelled invocation surfaces an error and releases its supported resources. In-process custom stages must cooperate with Control. `Session::continuous_wave` opens a verified mono WAVE at a pinned authority revision.

With optional Core Audio, select an endpoint and construct an `OutputGrant`, optionally with an explicit approved peak. The normalized peak range and adapter/physical conditions are validated independently. Call `device::launch` with the grant, trusted catalog and configuration, and use DeviceRun for parameter, status, stop, cancel or release through join. If a local host is explicitly configured by its operator, the control requests are `device_discover`, `device_negotiate`, `device_start`, `device_status`, `device_stop`, `device_cancel`, `device_release`, and `device_parameter`. The host's selected authorization and the editor role gate physical operations. The [endpoint sample](../extensions/device-endpoint/src/lib.rs) uses a simulation by default; see [device evidence](validation.md#historical-device-scope) for the physical coverage.
