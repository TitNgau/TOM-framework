# TOM Text Exchange 1.1

`.tom` exchanges independently readable Text, properties, media associations, coordinate mappings and source evidence. A host binds authorized source media when it needs to use a mapping. Project checkpoints and raw media have their own storage formats.

The [1.0 specification](../1.0/text-exchange.md) defines the common UTF-8 JSON Lines framing, exact numbers, SHA-256 footer, reference closure, row types and soft extension model. This page adds the native media representation. TOM 2.0 reads the original 1.0 layout. Documents without a native declaration may continue to use 1.0.

## Native declarations

A document that declares native media uses header `major:"1"`, `minor:"1"` and includes `"native-media-1"` in `requires`. A verifier rejects a native layout under the 1.0 header. Existing unknown required features retain their refusal behavior.

Media identity continues to contain an explicit container digest, canonical decoded digest, stream and selected channel. In `format`, native declarations use `layout:"native"`. The interpretation pins the provider, implementation, timing/color or sample interpretation and request digest. Audio includes sample representation, valid bits, rate and count. Visual includes pixel format, dimensions, orientation, color/alpha, count, duration and a digest of the timed grid. For that native digest, use the compact JSON array of reduced decimal-string rational pairs, including the exclusive final boundary. A static Visual reports zero timed frames. The [Rust wire types](../../crates/tom-exchange/src/native.rs) and [Python reader](../../tools/tom-exchange/tom_text_exchange.py) implement the field and axis rules.

Offline verification can retrieve Text even if a related media file is inaccessible. It can validate the declared mapping and its bounds. A verified binding additionally proves that the host reconstructed the declared representation from an authorized source file. The accepted native contract covers source-backed media. Graph and composition results have separate provenance and storage.

## Import and export

- Build a new selected package through `text_exchange_create {document, maps, texts, file}`.
- Open and page with `text_exchange_open` and `text_exchange_page`.
- Supply a granted path for every required media record using `text_exchange_verify_binding {handle, record, file, assume_sdr?}`. Use `assume_sdr:true` only when the source interpretation explicitly did so.
- Submit `text_exchange_import {handle, proofs, expected}`. The host revalidates the files and atomically admits the canonical data and facts. Binding and import use the [host media limits](resources.md).
- Export the retained original package through `text_exchange_export`, or construct a newly selected document. The [native quickstart](quickstart.md#run-the-native-media-and-resource-policy-examples) writes the same sample through Rust and Python and exercises cross-project binding, offline Text and rejection of a substituted source.
