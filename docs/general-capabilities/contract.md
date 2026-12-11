# General media extension

Implementation base `6af757f6c2fe3825dc4161b9f309b8c3f02c460d` is the verified public main of TitNgau/TOM-framework. The published `v1.0.0` source is `96c3a76f01cb068af08a938718c27ab89f4ae06f`. Only five Markdown files differ between the two. The internal development tree and its historical evidence are outside this checkout.

## Contracts

- Audio content is an immutable single signal. Sample representation, storage width, byte order and valid bits describe the decoded bytes. Sample rate and half-open integer sample ranges locate that signal. Container, codec, stream, channel index, layout, source clock and evidence have independent fields. Multichannel import selects individual signals in declared order and records their roles. Containers and decoded content have separate SHA-256 digests.
- A provider supplies bounded reads from a finite, pinned source. Imported canonical content is hashed and validated by TOM. The reference backend materializes with bounded buffers. Its source snapshot and the pending content both count against the byte budget. The verified project owns the result. Missing or changed resources fail media reads. Text, Relations and descriptors remain queryable.
- Public computation requests fix immutable inputs, input ranges, operation/configuration, output representation, rounding and clipping policy, and limits. Request identifiers are scoped to the authority and checked against the request digest. Worker completion stages bytes. Explicit publication checks the expected revision and registers the result atomically. Reload and reads use the stored bytes. They require no provider or computation run. Query, cancellation, unrelated edits and publication retain separate entry points.
- Visual descriptions preserve actual ordered presentation boundaries, a source origin, dimensions, orientation and known color/Alpha interpretation. Each frame covers a half-open interval. Static images use an explicit use interval. Unsupported transforms or color interpretations return a failure. The output composition grid is independent of the source clock.
- A placement is the public identity of a use in an organizational domain. Its immutable object reference and selected range identify source content. Local configuration is saved separately from the object. A caller batches a confirmed action as one transaction. Scoped history compensates only supported actions with verified write and dependency sets. Version, resource and global history semantics remain authoritative.
- New IPC operations use the existing authenticated local socket. New large counts and sample coordinates are decimal strings. Time in new operation payloads uses two decimal strings when either component is not schema-bounded to a safe integer. Media pages are explicitly bounded. Bulk storage and worker processing use file blocks outside the control transport.

## Initial capability targets

The implementation outcomes are recorded in the [acceptance report](report.md). The table below records the original targets.

| Capability | Can describe | Target reference implementation | Measured scope |
| --- | --- | --- | --- |
| Audio representation | S16, S24, S32, F32, F64 | Native-width little-endian S16, S24, S32 and F32 | Pending |
| Media providers | Finite source, stream, channel, sample/frame range | FFmpeg, independent Rust provider | Pending |
| Visual | Source clock, exact boundaries, image and sequence, color and Alpha | Representative SDR 8-bit formats with explicit interpretation | Pending |
| Computation | Pinned rational parameters, formats, ranges and output policies | File blocks with state, bounded output, explicit publication | Pending |
| Instances and history | Placement, source range, local parameters and optional scope | Revision-checked atomic edits and conservative dependency checks | Pending |
| Clients | Shared authority and versioned identities | Rust SDK, Python and TypeScript IPC | Pending |

## Version impact

| Surface | Intended change |
| --- | --- |
| Rust | Add native media value, provider interfaces and task methods. An additional public ObjectVersion case affects exhaustive Rust matches. Existing S16 and finite backend APIs retain their meaning. |
| Project | A new minor identifies checkpoints with the extended vocabulary. Reading the current 1.1 format remains available. Earlier readers reject the new minor. |
| IPC | Protocol 1 framing. New operation names and an explicit capability version. Existing operation payloads retain their meaning. |
| .tom and .tomc | Keep existing encodings. New media or computation structures outside those encodings receive a clear rejection where applicable. |
| Framework | Local development version `1.0.0-general.0`. Public SemVer is deferred to release review because the additional Rust enum case affects exhaustive matches. |

## Acceptance limits fixed before implementation

Reference environment is the local macOS arm64 host with Rust 1.89.0, FFmpeg 9.0.1 and Python 3.11.9. Baseline audit identified the existing finite C service's 1,000,000-sample ceiling, its 25-frame port and the finite compositor's use-count ceiling. Existing regressions are compared with a clean build from the exact base. New-path acceptance uses synthetic deterministic fixtures and separate process measurements.

| Scenario | Gate |
| --- | --- |
| First loop | At least 120 seconds at 48 kHz and >1,000,000 samples. S24 and F32 input and staged output byte/sample checks, plus save/reopen readback. Long compute <= 30 s, host peak RSS <= 128 MiB. |
| Two-hour audio | 7,200 seconds at 48 kHz, 345,600,000 samples. Completed output and independent digest. Computation <= 240 s, host peak RSS <= 128 MiB, per-task temporary storage <= 2 GiB. |
| Control during a live job | Local revision query latency p95 <= 250 ms. Software cancellation observed <= 1,000 ms for tested input. |
| Early composition | At least 30 seconds at 320 x 180 or larger and at least 9 uses. End-to-end <= 180 s and <= 512 MiB host peak RSS. Actual video boundaries and independent frame/sample checks. |

These limits are acceptance gates for the named fixtures, host and backends. Buffer, frame-count and scratch limits are runtime contract fields. Platform, real-time, arbitrary backend latency and high-end codec qualification require separate evidence.

## Stage two acceptance gates

The first-stage implementation is frozen at `65c432891528713b54165f198a162a071d7b080c`. The closure work uses an independent local branch. Qualification remains limited to this host and the named fixtures.

| Scenario | Gate |
| --- | --- |
| Native media and Text | S24 Audio, F32 Audio and timed Visual with authored ContentMaps. Save and reopen, validate and read Text offline, rebind original files in another authority, compare all native SHA-256 values and exact coordinates. Reject changed source or incomplete proof without partial admission. |
| Native serial and fan-out/fan-in C | A persisted Definition/Configuration/Use, export Definition and Configuration, reopen and rebind target-local Use, identical outputs across authorities and two processing block sizes. Fixed fixtures check Delay latency/tail, state, output count, provenance and budget rejection. |
| Scoped actions | Create/delete placement, advance immutable Text version and retarget, replace a ContentMap or semantic Relation, change computation configuration, and undo/redo an atomic batch. Confirm different outcomes for undoing a deletion and undoing an action whose target was subsequently deleted. |
| Scale and reads | At least 1280 x 720 at reference frame cadence with 72 output frames or more. Compare independent RGBA/sample evidence, count physical and logical stored bytes, enforce temporary scratch <= 2 GiB and process peak RSS <= 256 MiB, finish within 180 s. Compare at least 24 repeated reads and report verification bytes, elapsed time and allocation. |
| Delivery | Verify the source archive in a fresh build. Archive contract, index, exactly eight indexed JSON receipts, logs and reproducibility material. The long WAV remains a reproducible local fixture. |

Expanded media support does not change the OCPR vocabulary. Contract evolution and measured reference capabilities are documented separately.

## Stage two public contracts and versions

| Surface | Stage two contract |
| --- | --- |
| Framework and Rust | Local development version `1.0.0-general.1`. Public native exchange builder, graph execution through the existing registered Audio Use entry, expanded scoped actions, a verified range lease, and renderer discovery/registration. `LayerTransform` gains a rational angle and sampling selection. Rust struct literals and exhaustive enum matches may require adaptation. |
| Project | Writes `tom.project` 1.3. Reads 1.1 and 1.2, including first-stage scoped history. The new scoped delta includes presence, absence and after-images of every affected key. Its membership snapshots preserve immutable catalogue versions. |
| Text exchange | `.tom` 1.0 retains its legacy layouts and modes. Native declarations require `.tom` 1.1 with `requires:["native-media-1"]`. Readers reject native declarations under a legacy header. Authored export can select independent Text and ContentMaps. An older reader rejects the new required capability. |
| Computation exchange | `.tomc` 1 remains the original vocabulary. A package with any `NativeAudio` port uses version 2. Definition, nested wires and Configuration carry their immutable references. Each receiver creates its own Use with explicit local ObjectRefs and ranges. A version 1 document cannot declare native ports. |
| IPC | Protocol 1 framing and published legacy request shapes continue. Additions include `text_exchange_create`, native binding with an explicit SDR assumption and Visual backend selection. Scoped placement and mapping coordinates use exact decimal integer strings and reduced rational string pairs where 64-bit precision is required. |

### Native Text exchange

A declaration names the original stream and channel, source/container SHA-256, canonical decoded SHA-256 and request digest. Audio carries signed or floating sample representation, valid bits, sample rate and sample count. Visual carries stored pixel format, dimensions, orientation, color/Alpha, frame count, exact duration and a SHA-256 of the entire presentation boundary sequence. The grid digest uses the compact JSON array of normalized decimal-string rational pairs from first boundary to exclusive end. Static Visual declares zero timed frames. Source time base, actual start, decoder identity and interpretation are independent evidence.

An offline reader can validate the closed Text and mapping structure, including declared axis bounds, and extract Text without opening media. It cannot certify that an external file matches the declaration. The authority decodes the granted original and compares the full interpretation plus both digests. Import rechecks the files after proof issuance. Staged native bytes and all logical declarations publish in one revision or are rolled back. Intermediate provider copies are removed when canonical staging is ready. The initial native wire mode covers source-backed Audio/Visual. Computed media need a separately defined portable provenance contract.

### Native graph execution

The executor uses the already compiled, topologically ordered plan for native built-in leaves. A request pins the Use, Configuration, Definition, exact input ranges, quantization policy and budget. Each node reads finite blocks. Its declared output width and clipping policy apply before the next node consumes its bytes. Each independent input cursor seeks within verified content, including two branches that share the same upstream file. Serial dependencies and independent fan-out/fan-in are executable. A single worker evaluates nodes in dependency order. The selected output must originate at a node.

State begins at zero for the requested range. Delay accumulates integer latency and may extend the tail by its declared sample count. Fan-in requires equal lengths, latency and tail. One-pole state and Delay state do not reset at processing block boundaries. Provenance names the source versions, pinned configuration and usage, input ranges, total latency/tail and planned temporary bytes. The graph budget charges every intermediate and the final publication copy. The working-block budget and declared node ceiling are applied per sequential node. Processing progress counts completed samples across nodes.

### Scoped actions and native reads

Scoped atomic actions can create/delete or update a Placement within its domain, register or reactivate Text versions, move a reference to a new active version, change the pinned Configuration of an instance, and create or replace authored ContentMaps and Relations. Exchange- and run-owned facts retain their dedicated entry points. Compensation compares the full recorded after-image, checks later writes and linked dependencies, then verifies the tentative authoritative result before recording a new revision. An independent deletion can block undo of an earlier edit. Undoing the deletion's own action restores the recorded placement. The 1.3 reader reconstructs first-stage actions from their original 1.2 after-images.

A verified range lease hashes one opened canonical file, then checks the open file's metadata before each bounded seek. The data path uses raw frame or sample offsets. On Unix the stamp includes change time as well as length and modification time. Leases pin the verified descriptor. Local canonical storage is immutable by contract.

A Visual transform describes crop, target geometry, rational degrees and sampling selection independently of an installed renderer. The built-in renderer advertises right-angle rotation and nearest sampling. An installed renderer declares supported sampling and angle classes and must return the requested canonical output canvas and grid. The general model can express rational rotations and other filters without assigning them to the reference renderer.

## Follow-up corrections to general.1

The [targeted review update](targeted-review.md) defines the host media policy and effective scoped compensation introduced in the local general.2 build. The earlier tables preserve the general.0 and general.1 qualification results.
