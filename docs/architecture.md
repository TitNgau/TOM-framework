# Architecture

This guide maps the V0.5 architecture to the 0.5.1 workspace. The design separates application views, stored authority, and actual delivery.

```mermaid
flowchart TD
    View["Application views, users, and external AI"] --> SDK["tom-sdk and local IPC"]
    SDK --> Model["Model, Query and Editing"]
    SDK --> Runtime["Finite or continuous Runtime"]
    Model --> Persistence["tom-local checkpoints and bindings"]
    Runtime --> Provider["Provider or continuous Source"]
    Runtime --> Effects["Computation and Sink"]
    Effects --> HAL["Optional Core Audio output"]
    Model -. "Explicit revision and verified resource binding" .-> Runtime
```

## Workspace dependencies

| Crate | Responsibility and workspace dependencies |
|---|---|
| [tom-core](../crates/tom-core/) | Identity and version types, rational time and spans, authority checkpoints, Model, Query, and atomic Editing. Workspace-independent. |
| [tom-local](../crates/tom-local/) | Directory ownership, integrity-checked snapshots and resource bindings. Uses Core. |
| [tom-media](../crates/tom-media/) | File Provider and finite render, cancellable external processes, bounded continuous execution, native worker and device abstractions. Uses Core. |
| [tom-coreaudio](../crates/tom-coreaudio/) | Apple Silicon macOS HAL output reference adapter. Bridges Rust to local C++ and Apple system frameworks. Uses Media. |
| [tom-sdk](../crates/tom-sdk/) | In-process Session API, local Unix transport, exchange, capability discovery/invocation and Rust runtime re-exports. Uses Core, Local, Media and optional Core Audio. |
| [tom-cli](../crates/tom-cli/) | Command-line authority operations and local service host. Builds the `tom` executable from Core, Local and SDK. |

## Model, Editing, Query, and View

The Model is the authority for registered versions, relations, current uses, and history. Query observes a particular revision. Editing checks that revision and validates the batch atomically. Once registered successfully, an immutable version identity stays reserved. Undo and redo apply reversible changes with independent history steps. Composition preferences, UI state, and an application-specific workflow belong to the caller. Multiple views can use the same read and edit rules.

Local persistence keeps working state and its history in a checksummed directory snapshot with a single writer and verified file bindings. Saving is explicit. Reopening restores state and history into a fresh writer session. Compact schema 4 is an explicit option. See [checkpoint and exchange boundaries](exchange.md#local-project-checkpoints).

## Media, computation, and adapters

The finite file Provider makes a private working copy, probes allowed formats, and verifies members, decoded content, and interpretation. Finite composition uses explicit clips, time, gain and layout to write a media file. FFmpeg and FFprobe are external programs in this path. Cancellation and errors are handled by the host. Reading a stored use can pin a revision and resolve verified content.

The continuous Rust contract flows from Source through zero or more Computations to Sink. Plans bound block size, queue capacity, media memory, diagnostics and lifecycle. The data path can run directly from a transient source without registering media. A stage declares format and history requirements. Optional outputs have separate budgets and observable failures. A physical output adds adapter discovery, an explicit grant, data checking and clock/qualification conditions.

Trusted third-party executables can be registered through the SDK for supported resource, computation, visual, or Intelligence contracts. The Chromium reference adapter and VST3 worker are local integrations with their own dependencies. Application decisions and semantic suggestions enter through the same public authority operations as human input. The current implementation and its exercised limits are listed in [Capabilities](capabilities.md).
