"""Package a sanitized, self-contained edit from a generated reel directory."""

import argparse
import hashlib
import json
import shutil
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
NAMES = ("film-en", "film-zh", "en-1920", "zh-1920", "zh-1440")


def write_json(path, data):
    path.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf8")


def package(folder, dest):
    if dest.exists() or dest.with_suffix(".zip").exists():
        raise FileExistsError("Use a fresh output directory and ZIP name")
    dest.mkdir(parents=True)
    media = dest / "media"
    media.mkdir()
    included = {}
    for name in NAMES:
        template = folder / f"{name}.template.json"
        bindings = json.loads((folder / f"{name}.bindings.json").read_text(encoding="utf8"))
        shutil.copyfile(template, dest / template.name)
        for key, original in bindings.items():
            # Never archive a private clip. Bind our checked-in example video instead.
            asset = (
                ROOT / "assets/showcase/voxy-rig-capability-demo.mp4"
                if key == "outdoor"
                else (folder / original).resolve()
            )
            if not (asset.is_relative_to(folder) or asset.is_relative_to(ROOT / "assets/showcase")):
                raise ValueError(
                    "Only locally generated assets or repository examples may be packed"
                )
            target = media / asset.name
            if target in included and included[target] != asset:
                raise ValueError(f"Collision for {asset.name}")
            if target not in included:
                shutil.copyfile(asset, target)
                included[target] = asset
            bindings[key] = target.relative_to(dest).as_posix()
        write_json(dest / f"{name}.bindings.json", bindings)

        def resolve(item):
            if isinstance(item, dict):
                return {k: resolve(v) for k, v in item.items()}
            if isinstance(item, list):
                return [resolve(v) for v in item]
            if isinstance(item, str) and item.startswith("slot:"):
                return bindings[item[5:]]
            return item

        write_json(
            dest / f"{name}.json",
            resolve(json.loads(template.read_text(encoding="utf8"))["screenplay"]),
        )
    shutil.copyfile(folder / "titles.json", dest / "titles.json")
    shutil.copyfile(HERE / "rebind.py", dest / "rebind.py")
    (dest / "README.md").write_text(
        """# StageCut · Launch Cut

Use the StageCut executable built from this checkout and its matching runtime. Run from this folder.

~~~sh
stagecut validate film-en.json --json
stagecut review-sheet film-en.json -o sheet.png
stagecut render film-en.json --narration titles.json -o demo.mp4
stagecut render zh-1920.json -o mobile.mp4
~~~

The English and Chinese 60 s cuts use film-en and film-zh. The 24 s trailers use en-1920, zh-1920 and zh-1440. Their suffix denotes height. The outdoor clip defaults to repository footage. Replace outdoor in a bindings file with a local SDR landscape shot of at least 6.25 seconds to try a new LUT comparison.

~~~sh
python rebind.py film-en.template.json film-en.bindings.json -o remix.json
~~~

Template assets are local. Only share slot-only JSON over trusted HTTPS. The typography and 3D plates are rendered assets. The generator sources live under examples/product-reel in the repository. Footage comes from StageCut assets/showcase. The music adapts J. S. Bach, BWV 846, opening of the Prelude from the 1866 Bach-Gesellschaft edition edited by Franz Kroll. This package contains no user camera originals.
""",
        encoding="utf8",
    )
    files = sorted(p for p in dest.rglob("*") if p.is_file())
    (dest / "SHA256SUMS.txt").write_text(
        "".join(
            f"{hashlib.sha256(p.read_bytes()).hexdigest()}  {p.relative_to(dest).as_posix()}\n"
            for p in files
        ),
        encoding="utf8",
    )
    with zipfile.ZipFile(
        dest.with_suffix(".zip"), "x", compression=zipfile.ZIP_DEFLATED, compresslevel=2
    ) as archive:
        for p in files + [dest / "SHA256SUMS.txt"]:
            archive.write(p, p.relative_to(dest))
    with zipfile.ZipFile(dest.with_suffix(".zip")) as archive:
        if archive.testzip() is not None:
            raise ValueError("ZIP checksum failure")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("generated", type=Path)
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    package(args.generated.resolve(), args.destination.resolve())
