"""Optional local-only bootstrap of verified offline assets after packaging."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import uuid


def sha3(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha3_256").hexdigest()


def main():
    cli = argparse.ArgumentParser()
    cli.add_argument("--app", required=True, type=Path)
    cli.add_argument("--assets", required=True, type=Path)
    args = cli.parse_args()
    root = args.app.resolve()
    if root.drive.upper() == "C:" or not (root / "rust-preview.marker").is_file():
        raise ValueError("expected isolated, non-C Rust preview")
    lock = Path(__file__).resolve().parents[1] / "source/pdf2zh_next/desktop/assets.lock.json"
    rows = json.loads(lock.read_text(encoding="utf8"))
    target = root / "home/.cache/babeldoc"
    if target.exists() or (root / "home").exists():
        raise ValueError("seed only before first launch, never change existing user data")
    temporary = root / f".assets-{uuid.uuid4().hex}"
    temporary.mkdir()
    for row in rows:
        rel = Path(row["path"])
        if rel.anchor or ".." in rel.parts:
            raise ValueError(rel)
        source = args.assets / rel
        dest = temporary / rel
        dest.parent.mkdir(exist_ok=True, parents=True)
        shutil.copyfile(source, dest)
        if dest.stat().st_size != row["bytes"] or sha3(dest) != row["sha3_256"].lower():
            raise ValueError(f"asset verification failed: {rel}")
    target.parent.mkdir(parents=True)
    temporary.rename(target)
    print(f"Verified {len(rows)} assets, {sum(row['bytes'] for row in rows)} bytes")


if __name__ == "__main__":
    main()
