# Formal media regression fixtures

These three files are synthetic E02 fixtures generated from integer PCM and small grayscale frame patterns. The E02 originals are retained separately. The exact bytes are copied here for standalone source-package regressions, with SHA-256 values in SHA256SUMS. The generator requires Python 3 and FFmpeg with libx264 and ALAC. The checked-in snapshots are the regression inputs. A different FFmpeg build may produce container bytes with a different digest.

    shasum -a 256 -c fixtures/media/SHA256SUMS
    python3 fixtures/media/generate.py --output /absolute/path/to/new-output-directory
