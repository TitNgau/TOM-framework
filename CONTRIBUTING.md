# Contributing to TOM

Start with the [quick start](docs/quick-start.md). Run the source checks with `bash tools/check-release.sh`. The script checks formatting, strictly lints and builds the workspace, runs default tests and an independent Rust endpoint test, and runs the three media examples plus the compatibility check. Document additional checks for the features you change.

For a bug report, give the version, operating system, feature flags, precise reproduction commands and observed behavior. Prefer a small generated input and remove local paths, credentials and private assets. Follow [Security](SECURITY.md) for vulnerability reports.

For a feature request, describe the missing public behavior, the current integration point and a concrete use case. The [foundation](docs/foundation.md) and [extension guide](docs/extensions.md) explain which constraints apply to submissions. An external extension is a way to test an integration against the same public interfaces used by applications.

For a code change, keep the diff focused. Document effects on SDK contracts, revisions, immutable versions, persisted projects, exchange versions and device grants. Include the actual test commands and results. Provide provenance and redistribution terms for any added dependency or test asset.
