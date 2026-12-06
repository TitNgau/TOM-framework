# Extensions and local adapters

TOM's public interfaces accept compatible independently built functionality. A stage declares what it accepts and produces. Sample rate, channel or pixel layout, time, precision, stream history, execution budget and resource authority remain part of that contract.

```mermaid
flowchart LR
    File["File Provider or generated Source"] --> Run["Public runtime contracts"]
    Model["External Intelligence adapter"] --> Client["Application and SDK"]
    Client --> Run
    Stage["Rust Computation or optional VST3 worker"] --> Run
    Run --> Sink["File, memory, or authorized device"]
    Visual["Trusted Chromium visual adapter"] --> Client
```

## Rust stages and endpoints

A native Source supplies position and payload in its declared format. A Computation declares version, history needs, tail and delay. A Sink consumes verified blocks. A Plan specifies size, queue depth, byte and trace budgets, termination rules and optional software clock. A Control handle supports explicit time/parameter changes within the stage contract, stop or cancellation as appropriate. Use [the independently built first-difference stage](../extensions/continuous-difference/src/main.rs) for a bounded working implementation and [the simulated endpoint](../extensions/device-endpoint/src/lib.rs) for DeviceAdapter and OutputEndpoint behavior.

Higher-level integrations can use a Provider for finite resource ranges. Device adapters perform their own discovery, format, peak, and use checks. The framework also checks the caller's selected output grant and data limits. A persisted ID or an exchange reference cannot create a grant.

## Trusted executable protocol

Register an executable below the authorized extension root with the editor API. Discovery calls `describe` and identifies the version, implementation, kind, format, and per-call bounds. Requests select the registered capability ID and version. Calls pass a JSON request through stdin, take the JSON response from stdout, and leave stderr for diagnostics. The initial resource/operation ABI passes the verb as argv. Field names for supported initial kinds are `id,version,implementation,kind,format,max_samples`.

| Kind | Example boundary |
|---|---|
| Resource | The `read` verb receives an authorized file's raw bytes (up to 256 KiB) and returns mono S16 samples and rate. The host checks the declared count and derives PCM evidence. [AU reader](../extensions/f3/resource_au.py). |
| Operation | The `run` verb receives mono PCM and rate, and returns a namespaced type and compatible public payload. The first-stage limit is at most 65,536 samples and bounded response/time. [Operation example](../extensions/f3/operation.py). |
| Computation | Declares a compatible compute contract and a comparison rule. The caller may verify the actual result against an explicit reference. |
| Intelligence | Declares model/resources, rate, context and precision. An explicit analysis call returns output, coverage, and a receipt. Preserve the returned precision and provenance when registering descriptions. Install model weights and their runtime independently. |
| Visual | Trusted code/component resources and requested times are identified by manifest and digests. Rendering returns bounded RGBA frames. Chromium-specific instructions follow below. |

The supported protocol uses explicit registration, limits, independent filesystem scopes where implemented, and cancellation/cleanup. Subprocesses and adapters remain within the host user's OS authority. Keep untrusted models, plug-ins, executables and component code outside this trust boundary. See [Security](../SECURITY.md).

## Optional Chromium and VST3

The included [Chromium adapter source](../extensions/f4/chromium.mjs) expects `TOM_F4_CHROME` to identify a locally installed browser executable and `TOM_F4_NODE_MODULES` to identify a compatible module directory. The cancellation check exercised a local Chrome 158, Node 24, `puppeteer-core` 25.13.0 and `pngjs` 7.0.0. Owners of a trusted component supply its code, assets, engine revision and digests. The browser executable and modules are external. See the [optional check](validation.md#reproduce-local-checks).

On the verified macOS platform, [build the VST3 worker](../adapters/vst3/build.sh) from the included C++ bridge and an explicit, locally prepared [VST3 SDK source tree](https://github.com/steinbergmedia/vst3sdk) with its submodules. The build used 3.8.1 build 84, commit 3cdf9ca5d1f5b1b21e0a86832aa4abe55607bd96. The worker output directory must be new:

```sh
work=$(mktemp -d /tmp/tom-native.XXXXXX)
bash adapters/vst3/build.sh "$VST3_SDK" "$work/worker-build"
```

Provide worker and authorized plug-in paths explicitly in the Rust [native Settings](../crates/tom-media/src/continuous/vst3.rs). Binary modules are installed by their users. A worker separates instances and their failure lifecycle; it runs trusted plug-in code at the current user's privilege.
