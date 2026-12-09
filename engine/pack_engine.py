"""Pack the slim engine for distribution.

Removes from the PyInstaller onedir build everything that the first-run
provisioner downloads on demand:
  - `_internal\\nvidia\\`          (914 MB of duplicate CUDA DLLs)
  - `_internal\\ctranslate2\\`     CUDA DLLs (828 MB): cublas/cublasLt/nvrtc

Left in the core: ctranslate2.dll, libiomp5md.dll, cudnn64_9.dll (0.3 MB),
all python packages -> ~220 MB.

Usage:
    python pack_engine.py                (src = engine\\dist\\OpenTranscribe-engine)
    python pack_engine.py --out DIR
    python pack_engine.py --src DIR
"""

import argparse
import os
import shutil
import sys

ROOT = os.path.dirname(os.path.abspath(__file__))
DEFAULT_SRC = os.path.join(ROOT, "dist", "OpenTranscribe-engine")
DEFAULT_OUT = os.path.join(ROOT, "release", "OpenTranscribe-engine")

# DLLs moved to the `cuda` addon (auto-downloaded from PyPI wheels).
CUDA_DLLS = {
    "cublas64_12.dll",
    "cublasLt64_12.dll",
    "nvrtc64_120_0.dll",
    "nvrtc-builtins64_129.dll",
}

REMOVED_TOP_DIRS = {"nvidia"}


def dir_size(path):
    total = 0
    for root, _dirs, files in os.walk(path):
        for f in files:
            try:
                total += os.path.getsize(os.path.join(root, f))
            except OSError:
                pass
    return total


def ignore_patterns(src):
    removed_files = []

    def _ignore(directory, names):
        rel = os.path.relpath(directory, src)
        dropped = []
        for n in names:
            full = os.path.join(directory, n)
            if os.path.isdir(full):
                # Drop entire `nvidia` trees anywhere inside _internal.
                if n in REMOVED_TOP_DIRS and rel != ".":
                    dropped.append(n)
                    continue
            if os.path.isfile(full) and n in CUDA_DLLS and rel.replace(os.sep, "/").endswith("ctranslate2"):
                dropped.append(n)
                continue
        if dropped:
            for n in dropped:
                removed_files.append(os.path.join(directory, n))
        return dropped

    return _ignore, removed_files


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--src", default=DEFAULT_SRC)
    ap.add_argument("--out", default=DEFAULT_OUT)
    args = ap.parse_args()

    src = args.src
    if not os.path.isdir(src):
        print(f"[pack_engine] ERROR: source not found: {src}", file=sys.stderr)
        sys.exit(1)

    src_size = dir_size(src)
    print(f"[pack_engine] src:  {src}")
    print(f"[pack_engine] src size: {src_size / 1e6:.1f} MB")

    if os.path.isdir(args.out):
        print(f"[pack_engine] removing old output: {args.out}")
        shutil.rmtree(args.out)

    ignore, removed = ignore_patterns(src)
    shutil.copytree(src, args.out, ignore=ignore)

    removed_size = 0
    for f in removed:
        if os.path.exists(f):
            try:
                removed_size += os.path.getsize(f)
            except OSError:
                pass

    out_size = dir_size(args.out)
    print(f"[pack_engine] removed {len(removed)} files, {removed_size / 1e6:.1f} MB")
    print(f"[pack_engine] out:  {args.out}")
    print(f"[pack_engine] out size: {out_size / 1e6:.1f} MB")
    print(f"[pack_engine] savings: {src_size - out_size:,.0f} bytes "
          f"({(src_size - out_size) / src_size * 100:.0f}%)")
    print("[pack_engine] done. First run will download the CUDA addon into "
          "<engine>/cuda/ and the model from HuggingFace.")


if __name__ == "__main__":
    main()
