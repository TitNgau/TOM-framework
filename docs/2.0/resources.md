# Native media resource policy

Use `Session::open_with_media_policy(..., MediaPolicy)` in a Rust host. The CLI `sdk-serve`, `general-export-wav` and `general-export-mkv` read `TOM_MEDIA_POLICY_FILE` at startup. The file is a JSON object capped at 16 KiB. Use canonical decimal strings for byte values. Omitted fields take their defaults. The IPC client reads `general_discover.media_policy`; task requests carry their own budgets within those ceilings.

| Limit | What it governs | Default |
| --- | --- | --- |
| `max_task_working_bytes` | Requested in-process working buffers for the reference Audio and composition paths. Codec process RSS and system caches are measured separately. | 64 MiB host maximum. Default task request is 16 MiB. |
| `max_task_temporary_bytes` | Per-task logical scratch. Import charges the source snapshot plus canonical output. Composition charges the full canonical output. Native graphs charge intermediates and the publication copy. | 2 GiB host and default task allowance. |
| `max_session_temporary_bytes` | Sum of reserved scratch for Running and Ready jobs in the session. Reservations release on publication, failure or cancellation. | 8 GiB, with up to four active jobs. |
| `max_project_canonical_bytes` | Logical native resource bytes in the project at publication, deduplicated by digest. Stored historical and orphaned canonical files count. | `18446744073709551615` denotes an unconfigured project cap. |
| `max_export_bytes` | Maximum request for an individual WAV or MKV export. Encoding and file publication honor the requested output cap. | 2 GiB. Container-specific limits also apply. |

The reference path uses full canonical files on disk. Quotas apply to logical bytes. Filesystem allocation and free space, subprocess memory and concurrent host sessions require their own capacity planning. A Ready task refused at publication still owns its scratch, which can be released via cancellation. A pending export is cleaned up on errors. Verified reads retain digest and file-state checks.

The full-size acceptance used this policy. Each large job also requested 4 GiB of temporary storage.

```json
{
  "max_task_working_bytes": "33554432",
  "max_task_temporary_bytes": "4294967296",
  "max_session_temporary_bytes": "6442450944",
  "max_project_canonical_bytes": "8589934592",
  "max_export_bytes": "536870912"
}
```

For reference, the 900-frame 1280×720 RGBA8 output needs 3,317,760,000 canonical bytes. A two-hour 48 kHz F32 mono WAV in the test needs 2,764,800,044 logical bytes while its source copy and canonical content coexist. Inspect the [baseline test conditions](../general-capabilities/targeted-review.md) before selecting limits for other media.

[Trust and authorization](../1.0/trust.md) · [Public API](api.md) · [Quickstart](quickstart.md)
