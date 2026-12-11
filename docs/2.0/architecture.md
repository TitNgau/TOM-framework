# TOM Framework 2.0 Architecture

The [TOM and OCPR foundation](../1.0/foundation.md) defines Object, Computation, Property and Relation. Applications assemble them into their own time, spatial, ordered or hierarchical organizations. The [authority and Runtime architecture](../1.0/architecture.md) establishes immutable versions, revision-checked transactions, exact time, control/data separation and local resource boundaries.

## Native data path

A provider identifies and verifies an authorized source and exposes native media in an immutable canonical file. The Model records a `MediaObject` with its signal and origin. Reference Audio samples preserve storage width, rate and valid bits. Visual preserves decoded presentation boundaries separately from the composition grid. Work runs outside the authority edit path, stages files and obtains authority only at explicit commit. An application may reopen the resulting content and verify exact sample/frame reads through a pinned lease.

## Organization and composition

The authority stores local `PlacementSettings`, which can name a computation configuration and parameters. Scope labels group author transactions. Compensated transitions with matching before/after images leave no active dependency within the checked history interval. Effective shared dependencies and later conflicting writes retain their conflict checks.

The native finite Audio executor consumes Definition/Configuration/Use and emits a reusable selected result. The Visual path has a finite public Canvas and installable renderers. The Text exchange handler verifies authorized input to store mappings and attest their binding. Project 1.3 persists the authority and its necessary history. `.tom`, `.tomc` and project checkpoints each serve different resources.

[Public API](api.md) · [Resource rules](resources.md) · [Support matrix](support.md)
