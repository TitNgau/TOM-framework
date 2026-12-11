# TOM Framework

### Theory of Media

[简体中文](README.zh-CN.md) · [Quickstart](#quickstart) · [Documentation](#documentation) · [v2.0.0 Release](https://github.com/TitNgau/TOM-framework/releases/tag/v2.0.0)

**An AI-native, unified, and composable open-source framework for building multimedia applications.**

> **Define the rules, not the way to play.**

TOM Framework begins with a simple question: **if video, sound, images, and text are all forms of media content, why should every new way of creating with them require a new foundation?**

TOM (Theory of Media) is a theory of how digital media exists, relates, changes, and combines. At its core is **OCPR**: two fundamental building blocks, Object and Computation, and two fundamental mechanisms, Property and Relation.

TOM Framework is the open engineering implementation of that theory. It is not another video editor, nor does it prescribe a timeline, track, canvas, or node-based interface. It provides media building blocks that can be used independently, assembled like LEGO bricks, and extended over time. Human and AI creators can use the same underlying rules to create content, computation workflows, and new kinds of media applications.

**Build media products, not media infrastructure.**

Current release: **v2.0.0** · [Apache-2.0](LICENSE) · Verified release platform: Apple Silicon macOS.

## Why TOM?

Video editors, audio workstations, graphic design tools, subtitle editors, rich-media document editors, and AI creation tools tend to organize content around their own product designs. Their interfaces, project structures, editing workflows, and extension systems differ, yet many of the underlying problems recur: reading media, addressing content, preserving timing precision, composing assets, executing computations, maintaining mappings, undoing edits, and exchanging information between tools.

Consider an interview recording. One application transcribes the speech, another edits the transcript, a third cuts the audio, and a fourth creates subtitles. When these tools can exchange only standalone media files or plain text, the precise correspondence between words and the original recording can easily be lost. A new application may have to analyze the same material again.

In TOM, the recording and its transcript are independently existing content. The correspondence between them is also information that can be preserved, verified, and reused. Given sufficient boundary evidence, selecting a passage of text can locate the corresponding interval of the original audio. An application can explicitly request a linked media edit, or revise the transcript without changing the recording.

The same idea extends beyond transcript-driven editing: an image and its region descriptions, a script and its shots, music and its notation, sound and picture, or an asset and its processing effects can all be related through common underlying rules.

Rather than starting from a particular product, TOM starts from the fundamental building blocks. Its goal is to reduce duplicated media infrastructure and allow content, computations, and relationships to be recombined across applications under explicit contracts.

## OCPR: Two Building Blocks, Two Mechanisms

Inspired by the way physics studies complex systems through their constituents, properties, relationships, and laws of change, TOM describes the media world through a compact **2 + 2** structure:

| Fundamental building blocks | Fundamental mechanisms |
| --- | --- |
| **O — Object:** What content exists? | **P — Property:** What attributes describe content or computation? |
| **C — Computation:** What rule-based processing can be performed? | **R — Relation:** How are content and computations associated, composed, or connected? |

O and C are the building blocks. P describes them, and R connects them. These are not four equivalent media types.

### O · Object: Three Fundamental Forms of Content

An Object is classified by the form in which its content exists, not by its application-specific purpose or file extension.

| Fundamental form | Meaning | Examples |
| --- | --- | --- |
| **Visual** | Content expressed visually in two dimensions | Images, graphics, video frames |
| **Audio** | Content expressed as a sound signal | Speech, music, ambient sound; each fundamental Audio is a single signal |
| **Text** | Content expressed through text and abstract symbols | Transcripts, subtitles, novels, scripts, musical notation, code, prompts |

Text is not merely metadata attached to Audio or Visual. It can exist, be stored, edited, and referenced independently, with no inherent playback duration. A prompt is a use of Text, not a fourth fundamental Object type. A static Visual likewise needs no inherent duration.

Fundamental Objects can be combined into composite Objects. Two Audio Objects can form stereo content. Visual, Audio, and Text can form video content with dialogue and subtitles. Composites can themselves be composed recursively. A composite has its own identity and version, while its members remain individually referenceable. Composition does not require duplicating or re-encoding the original media.

### C · Computation: Open Computational Building Blocks

A Computation is a rule-based capability that produces verifiable results under explicit input, parameter, state, and execution conditions.

Gain, delay, mixing, visual transitions, text extraction, and concatenation can all be independent computational building blocks. Gaussian blur, equalization, or other third-party processing algorithms can be introduced through applicable contracts. **A computation does not belong to a particular asset or a particular application.**

A C can be defined, configured, stored, and distributed before it is associated with any specific audio recording, image, or project. It may accept zero, one, or multiple inputs. Actual execution must satisfy its port, format, resource, and authorization requirements.

Multiple computations can be connected into a new composite C with explicit inputs, outputs, and selected exposed parameters. A composite can in turn participate in another composition.

For example, the quickstart composes two independent Gain computations into a reusable resource. Each halves the signal amplitude, so the composite produces one-quarter of the original amplitude. The same computational resource can run in another project without copying a specific asset or redefining the algorithm.

### P · Property: Describing the Building Blocks

Property expresses intrinsic attributes, additional descriptions, parameters, and other information with a defined owner.

Sample rates, image dimensions, content descriptions, speaker labels, computation parameters, and run-result information can each be expressed under their appropriate contracts. Properties can carry provenance and verification conditions. They need not be embedded in the original media file or maintained as conflicting copies of the same fact.

### R · Relation: Connecting the Building Blocks

Relation allows independent building blocks to form meaningful structures.

| Direction | Examples |
| --- | --- |
| **O → O** | Text-to-audio mappings, audio-visual synchronization, composite membership, provenance |
| **O → C** | Binding specific content or a content range to a computation input |
| **C → O** | Explicitly committing a computed result as new content or a new version, with provenance |
| **C → C** | Serial processing, branching, merging, port connections, composite computations |

A Relation is not simply a line between two things. Content mappings, synchronization, operation bindings, provenance, and execution dependencies have distinct meanings. Unlinking a transcript from an audio editing operation need not erase their underlying content mapping. An ordinary semantic association does not implicitly trigger execution.

**Complexity comes from composition, not from endlessly adding fundamental concepts.**

## Build Media Applications Like LEGO

Imagine a set of LEGO bricks. You could keep them in a box, assemble them on a table, design an automated assembly line, or assemble equivalent digital structures in a virtual environment.

The fundamental shapes, attributes, and connection rules of the bricks do not need to change for each of these ways of playing. The table, assembly line, and tools are not themselves part of the brick system.

TOM takes the same approach:

| Concept | LEGO analogy | Meaning for media applications |
| --- | --- | --- |
| **OCPR** | Bricks, their attributes, and connection rules | Independent content and computations, plus the rules that describe and connect them |
| **Space** | A tabletop, assembly line, or virtual environment | Organizational spaces with different dimensions, order, hierarchy, time, or topology |
| **Tools** | Hands, assembly aids, or robotic arms | Interface controls, shortcuts, programmatic interfaces, and other ways to interact |
| **Intelligence** | The creator deciding what to build and how | Human or AI understanding, creation, and decision-making |

Space and Tools sit outside the OCPR theoretical kernel. They can be designed, combined, and replaced independently.

A collection of O and C can form an asset or computation library. Add ordering and hierarchy, and it can form a layer system. Add a time dimension, and it can form a video or audio timeline. Introduce two-dimensional coordinates, and it can form a canvas. Introduce ports and dependencies, and it can form a node-based workflow. These organizational structures can also be combined and nested.

The same image can be referenced by a library, a canvas, a document, and a timeline. Presenting it for five seconds on a timeline does not give the image itself an intrinsic five-second duration.

Track headers, playheads, time rulers, split buttons, and parameter knobs are tangible interaction points for public query, editing, computation, and runtime control capabilities. A creator may use a mouse, keyboard shortcuts, natural language, or independently designed tools without changing the underlying content and computation rules.

**Developers can create new bricks, or invent entirely new environments and tools for assembling them.**

## A Common Foundation for Human and AI Creators

AI-native does not mean that the framework depends on an AI model, or that every edit requires natural-language reasoning. TOM distinguishes open-ended understanding, creation, and decision-making (Intelligence) from Computation, which executes explicit rules.

A human editor may interpret an interview, choose what to keep, and decide how to structure a story. AI may propose the same editing intentions or generate new content. Both use common public registration, query, editing, and execution contracts, subject to the same resource and authorization rules.

An application can preserve the results of speech recognition, visual analysis, or generative models as Text, other Objects, Properties, and Relations, with their provenance and actual precision. Once committed, results can be reused without invoking the model whenever a project is reopened. The framework must not present segment-level recognition as character-level alignment, and it must not execute Text merely because it resembles an instruction.

AI can operate on content and computations directly through public APIs, rather than relying on screen recognition, button clicks, or simulated human interaction. A product can have no conventional timeline interface at all, or can support humans and AI working together.

## Two Open Resource Formats: .tom and .tomc

| Format | Purpose |
| --- | --- |
| **[TOM Text Exchange (.tom)](docs/2.0/text-exchange.md)** | Stores Text and its mappings, associations, properties, and provenance relating it to Audio, Visual, or other Text. |
| **[Computation Resource (.tomc)](docs/2.0/computation.md)** | Stores independent or composite Computation definitions, configurations, dependencies, and implementation-resource declarations. |

Standalone Rust and Python tools can read `.tom` without the original media, a project, or an AI model. When a mapping is needed for media operations, the target media and its interpretation must first be verified under explicit authorization. A `.tomc` resource can be read and distributed without a specific project or media asset; implementations and resources needed for execution must be separately verified and authorized.

TOM does not require all content to be converted into its own formats. Audio, images, video, and ordinary text documents can continue to use established native formats. Project state has its own persistence contract. Content, computation, and their relationships each have appropriate storage and exchange mechanisms.

## What Can You Build with TOM?

These examples show how different products can use the framework's shared media contracts.

| Application direction | How OCPR can be used |
| --- | --- |
| Video and audio editors | Organize assets as O, express synchronization and mappings through R, and process media with C. |
| Transcript-driven podcast and interview editors | Locate Audio or Visual ranges from Text selections when sufficient boundary evidence is available, and submit explicit media edits. |
| Audio production and processing tools | Compose, store, and reuse processing chains within applicable backend and execution conditions. |
| Graphic design, subtitles, and rich-media documents | Organize Visual, Text, and Audio while keeping spatial placement, order, and content mappings distinct. |
| Node-based workflows and automation | Use explicit computation ports and dependencies without requiring a conventional timeline. |
| AI creation and analysis applications | Integrate external intelligence through public contracts, preserve analysis evidence and generated results, and execute explicit operations. |

The framework does not prescribe a preferred product shape. Developers can select implemented capabilities from the [support matrix](docs/2.0/support.md) and introduce their own computations and adapters through explicit extension contracts.

### TOM Studio: One Official Way to Play

TOM Studio is the planned official open-source reference application, with its own product lifecycle. It will assemble selected organizational spaces, tools, and foundational computations to demonstrate how a genuinely usable media application can be built on TOM Framework.

Think of it as an official LEGO building example: a complete demonstration of one way to play, not a rule that every creator must follow. Third-party developers do not need to build on Studio or use its interface components. They can use TOM Framework directly to create their own applications.

## What is verified in 2.0

TOM Framework is implemented in Rust and provides a Rust SDK, CLI, and local Unix IPC. It separates the authoritative state of content and computations, editing transactions, organizational views, and runtime execution. Immutable version references, exact rational time, half-open ranges, atomic commits, undo/redo, resource verification, and bounded execution form its engineering foundation.

The design follows seven neutrality principles: source, destination, storage, execution, organization, algorithm, and application. These guide long-term design; they are not unconditional promises of support for every format, algorithm, or platform.

- **Native media.** Register S16, S24, S32 and F32 Audio through public providers, with stream and channel evidence, explicit rounding and clipping, and verified range reads. A read lease pins an immutable canonical resource.
- **Editing.** Apply instance parameters and group edits into atomic scoped actions. Continuous undo/redo works after reopening, with conflicts for live shared dependencies.
- **Exchange and computation.** Read Text offline and reconstruct its source-media bindings in another project. Reuse a versioned native Audio graph by exchanging its definition and configuration and binding new inputs.
- **Visual and resources.** Compose a finite canvas with the reference renderer or a trusted external backend. Reuse the committed output. Configure scratch, working and persistent resources, export sizes and cancellation through the public host contract.

The approved base verified two-hour F32 mono processing and 720p composition with 900 frames on Apple Silicon. The reference Audio graph executes built-in finite offline nodes and one selected output. Native `.tom` media binding uses verifiable source files. Complete versioned 2D Computation configuration is a future architecture step. The release provides Core Audio compilation coverage and a verified macOS arm64 binary package. The [support matrix](docs/2.0/support.md) details limits and tested behavior.

[macOS arm64 binaries](https://github.com/TitNgau/TOM-framework/releases/download/v2.0.0/tom-framework-2.0.0-macos-arm64.tar.gz) · [Source archive](https://github.com/TitNgau/TOM-framework/releases/download/v2.0.0/tom-framework-2.0.0-source.tar.gz)

## Quickstart

Use Rust 1.89.0 or later, Python 3.11, and FFmpeg with FFprobe on the path. The example generates its own inputs in a local temporary directory and requires neither an AI model nor TOM Studio.

```sh
git clone --branch v2.0.0 https://github.com/TitNgau/TOM-framework.git
cd TOM-framework
cargo build --locked --release --workspace
OUT="$(mktemp -d)/ocpr"
python3 examples/ocpr-quickstart/run.py --tom target/release/tom \
  --tom-exchange target/release/tom-exchange --out "$OUT"
```

This runnable minimal example registers Text, Visual, and Audio; queries a mapping from text to actual audio samples; builds composite content; reads `.tom` with standalone tools; reuses `.tomc` in two projects; and runs an external S16LE computation worker through the public registration interface.

[Quickstart, native media examples and their outputs](docs/2.0/quickstart.md).

## Documentation

| Document | Contents |
| --- | --- |
| [TOM theory and OCPR](docs/1.0/foundation.md) | Theory, neutrality, content and computation, spaces and tools |
| [Technical architecture](docs/2.0/architecture.md) | Authoritative model, transactions, versions, persistence, and runtime |
| [Rust SDK, CLI, and IPC](docs/2.0/api.md) | Public contracts and permissions |
| [TOM Text Exchange](docs/2.0/text-exchange.md) | `.tom` 1.1 open exchange specification |
| [Computation packages and extensions](docs/2.0/computation.md) | `.tomc`, computation ports, composition, and execution |
| [Support and limitations](docs/2.0/support.md) | Implemented and verified capabilities |
| [Host resource policy](docs/2.0/resources.md) | Work buffers, scratch, canonical storage, export and permissions |
| [2.0 release notes](docs/2.0/release-notes.md) | Release scope, compatibility, and acceptance |

## Contributing to TOM

TOM invites developers, creators, and researchers to explore new forms of media applications. Discuss the theory, public contracts, and real-world use cases through [Issues](https://github.com/TitNgau/TOM-framework/issues). Contributions to computational implementations, adapters, standalone tools, organizational spaces, and example applications are welcome.

The goal is to see different ways of creating emerge from common rules, not to make every application follow the same product design.

The framework is released under the [Apache License 2.0](LICENSE). External dependencies and resources used by optional adapters remain subject to their own licenses; see the [third-party notices](docs/third-party.md).

**Define the rules, not the way to play.**

Copyright 2026 ZTN. Project stewardship is TitNgau.
