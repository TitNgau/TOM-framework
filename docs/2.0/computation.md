# Computation resources in TOM Framework 2.0

`.tomc` packages independent or composite Definition and Configuration records and their required contracts. A receiver supplies its own media and constructs a Use for local execution.

The [original contract](../1.0/computation.md) defines `tom.computation` 1, Definition/Configuration/Use, explicit wire endpoints, resource declarations and execution prerequisites. Packages with original ports continue to use that vocabulary. The following section covers the new native port and finite Audio path.

## Native Audio and package version 2

`Port::NativeAudio { format }` pins sample representation, valid bits and rate. A package containing a native port uses `version:2`. The reader refuses native ports in a version 1 envelope. The wire schema uses explicitly named inputs and outputs. The 8 MiB package bound and limits for graph expansion still apply.

Through the SDK or local IPC:

1. Register a Definition and a Configuration. A graph Definition supplies named member wires. A Configuration pins its parameters and resources.
2. Register Use with an immutable input reference and half-open sample ranges. Request execution with `general_use_audio` (Rust `start_registered_audio_computation`). Specify sample conversion and the task budget.
3. Poll and commit the selected output explicitly. Record the produced signal, input ranges, Usage and Configuration, latency and tail. A failure or cancellation leaves the staged result unpublished.
4. Export through `computation_export` and register the package in the receiving project through `computation_import`. Construct a fresh Use with that project's selected Object versions. The reproducible graph example uses different blocks and verifies the exact same rendered samples.

The built-in native graph executor supports Copy, Gain, Delay, OnePole and Mix in finite offline execution. It evaluates branches in dependency order and produces one selected canonical output. Fan-in requires aligned lengths, latency and tail. Graph staging includes member outputs and a final publication copy. Standalone reference processing, the existing normalized ports and trusted single-node backend entry points have their own executable limits.

The native Visual compositor accepts an explicit 2D plan and can persist its rendered output with provenance. The future contract for complete versioned Visual layer configuration will name the canvas, timing, crop, transforms, opacity, sampling and selected backend, with Use supplying the input versions.

[Runnable package exchange](quickstart.md#run-the-native-media-and-resource-policy-examples) · [Host policy](resources.md) · [Support matrix](support.md)
