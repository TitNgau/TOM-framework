"""Integrity pins shared by the worker and the local-only bootstrap."""
from hashlib import file_digest, sha256
from pathlib import Path

SHERPA_VERSION = "1.12.38"
MODEL_SLUG = "sherpa-onnx-paraformer-zh-small-2024-03-09"
MODEL_REVISION = "63ddc3cd0f2810b68289a7b3876e62ef5d53d6df"
MODEL_FILES = {
    "model.int8.onnx": "3ef6c19369b912f7caf3cef8e545c5ccd1a33d9d7ec792a46668dc41c4b229ec",
    "silero_vad.onnx": "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6",
    "tokens.txt": "4b2d964e18b9cf139b473003b6698fb2ed9a2a5ec55b93daa677b28f578897aa",
}


def sha256_file(path):
    with Path(path).open("rb") as data:
        return file_digest(data, "sha256").hexdigest()


def model_identity(directory):
    entries = []
    for name, expected in sorted(MODEL_FILES.items()):
        actual = sha256_file(Path(directory) / name)
        if actual != expected:
            raise ValueError(f"checksum mismatch for {name}: expected {expected}, got {actual}")
        entries.append(f"{name}\t{actual}\n")
    return "sha256:" + sha256("".join(entries).encode("ascii")).hexdigest()
