# Foundation

Theory of Media V0.5 defines the rules from which applications organize media. A timeline, an analysis workspace, and a node editor can each present different views of the same kinds of state and media.

## Five concepts

| Concept | Meaning |
|---|---|
| **Object** | An entity with an explicit identity, immutable content version, interpretation conditions, and referenceable coordinates. The native concrete media forms are Audio and two-dimensional Visual. |
| **Prompt** | A meaningful expression with its own identity and versions. It can be a manuscript, transcript, subtitle text, summary, creative intent, or instruction to a model. A Prompt can exist independently of any Audio, Visual, or Project. |
| **Property** | An attributed feature, measurement, or parameter. Examples include sample rate, a language annotation, or a computation setting. Its owner and meaning determine its role. |
| **Relation** | A separately identified connection, such as a source, description, mapping, composition, or dependency. It can state endpoints, provenance, coverage, direction, and precision. Implementations support a defined subset of those endpoints and relation kinds. |
| **Computation** | A verifiable mechanical operation under agreed input, parameters, initial state, and rules. A comparison can be exact or follow explicitly stated numerical tolerances. A computation can be lossy while preserving the input and its provenance. |

The five concepts have no required hierarchy. **Intelligence** belongs to the caller or an explicitly integrated external capability. It can interpret media, propose edits, or create material. Its outputs can enter through the same public contracts as human work. The engine validates the specified data and behavior. A semantic relation alone does not execute code or determine an edit.

## Media, time, and organization

- Media data consists of samples or frames. A stream or buffer can carry it transiently. Registration establishes the explicit identity and immutable version of an Object when it is needed.
- Audio describes a single ordered signal. A multichannel buffer can carry several signals in a physical layout. A series of two-dimensional Visual frames forms moving images, and relations organize an audio/video combination.
- A file is a container or resource. A Provider can check its actual bytes, select a member, and deliver decoded data. A filename, file location, or device name is a locator or observation. Content identity also requires matching interpretation and range.
- A Clip is a scoped use of source media. A timeline, node graph, canvas, or mixer is an organization chosen by the application. A Project saves authoritative state, while the Runtime can consume an independent source. A Stream describes continuous delivery with explicit timing and lifecycle conditions.
- Logical time is represented by reduced rational values and half-open ranges. Discrete samples, frames, and pixels have their own grids. Source time, composition time, and the device clock each retain their role. A versioned text anchor and a media range may be related at segment or other supported precision. A segment observation cannot establish word timing.
- An edit changes references or creates distinct versions through a transaction. User interfaces can display a text selection as a source range, and then decide explicitly whether to trim a use, move it, or compose it with other material.

## Seven neutrality principles

| Principle | Design boundary |
|---|---|
| Source | Work with compatible inputs behind resource and source contracts. |
| Destination | Allow compatible consumers to store, deliver, observe, or reuse a result. |
| Storage | Allow both transient data and versioned persistent data. |
| Execution | Allow different finite, continuous, offline, and time-constrained executions under their own contracts. |
| Organization | Keep the media and computation rules independent of a particular application's organizing interface. |
| Algorithm | Permit alternative implementations that satisfy the applicable format, state, and comparison contract. |
| Application | Keep product decisions at the application layer and share the same public framework entry points. |

These are design principles. Available implementations and tested settings are documented in the [capability matrix](capabilities.md). Formats, clocks, resources, coverage, and permissions still matter for each binding.
