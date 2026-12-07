"""Prepare the Windows x64 OCR payload for installer/glance.iss.

Run with Python 3.12+ and MinGW objdump on PATH (or set OBJDUMP).
Run scripts/fetch-redist.sh separately for PawnIO.
"""

from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
from urllib.parse import quote
from urllib.request import urlopen
from uuid import uuid4

REDIST = Path(__file__).resolve().parents[1] / "installer" / "redist"
CACHE = REDIST / ".download"
SYSTEM32 = Path(os.environ["SystemRoot"]) / "System32"
MSYS2 = "https://repo.msys2.org/mingw/mingw64/"
TESSDATA = "https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/4.1.0/"

# MSYS2 mingw64 package, version including pkgrel, and SHA-256.
PACKAGES = (
    ("brotli", "1.2.1-1", "3163fae24021624b49d3372a6a7fe05c0f3e01b301e65fcbcb3a95557019fb2d"),
    ("bzip2", "1.0.8-4", "123768f30ae14ba654a6feb70f8526146a331bc85f831a91a549ffb3f6cbffc7"),
    ("curl-winssl", "8.23.0-3", "3b65fcb381dada924cd1dd936140b67eb3d57c4ec3cf65ed4504253932486b7a"),
    ("gettext-runtime", "1.0-1", "be68d7f260633284b910c588c6d82ee304a81c8817a686d2cd9df83f872c27af"),
    ("giflib", "6.1.3-2", "c7a3885c9072cb0345ecab1e9a30e6a790cebe052a02c8c593097e50f39323b2"),
    ("jbigkit", "2.1-6", "3db9e32abca5d208920a096e5ae01952f2d8a361780428b9646b6da6750f7321"),
    ("leptonica", "1.87.0-2", "741e6ef13b7994dd2ce166135f32e3c6c1bc4eeb7b657242a8aaf3b479a04d7f"),
    ("lerc", "4.1.1-1", "5bc170650bc02812a7c674a5f7b8ff2781b4bfa259ab2da2264c3008e2a04c72"),
    ("libarchive", "3.8.11-3", "72ffd8ccd4e55ece25799be463cc08b25780d76d7884c596f49b6dc67eca1960"),
    ("libb2", "0.98.1-3", "3c898f08c5f19e25dc6d7e39aa36b6f323141f0e62c5c50f089cd3f89711854c"),
    ("libdeflate", "1.27-1", "3b1bd840dd06d8b190c4c7261a2353a71778f88e030bd3841220e3fdcc04735e"),
    ("libgcc", "16.2.0-7", "6d1311b397ba33be542fd46bae3de60338bfd967e95e221847f01269e98983b8"),
    ("libgomp", "16.2.0-7", "4c5b9fdf1bb8ca44d7563498b90680af113de0682c54d6817b37aac083d30eaf"),
    ("libiconv", "1.19.1-1", "50e915aa36fdbe6c84acc8954e939275609ba051cdb4eeeff3884453c28efde0"),
    ("libidn2", "2.3.8-5", "988a94544c71fd425edc9f6aea57dcd90f73057cf046a2d78c6cd5ac7d381af8"),
    ("libjpeg-turbo", "3.2.1-1", "26474b95df3cb70abae8c74653d0ab0eb7ae22eeb2c2342c0d54313998a96b04"),
    ("libpng", "1.6.59-2", "8cf4e17ed9f592d23a5d1f1f8875c6a8da42eaf7772a997908565e94131cfc20"),
    ("libpsl", "0.23.3-1", "18fd9688fbacf1453cfa22a5e4869c8683955178355c0ad4724cf78035692996"),
    ("libssh2-wincng", "1.11.1-4", "cc6823f7e00e079e6771ba6b962ffa80eff872f4fb4c29d5f891640c76178f9a"),
    ("libstdc++", "16.2.0-7", "578db695632bdb5bafd716958c4caa62560f3de2633680b258ae6f684201276d"),
    ("libtiff", "4.7.2-2", "e330307e569ea912f6911d6ceae994d96ac68c27b4860c1f805ce9078439786c"),
    ("libunistring", "1.5-1", "0738a318261d8c7f77e47453d97aac9039f1c7b6068e64b2037005ae9f6a5859"),
    ("libwebp", "1.6.0-1", "360b1690d41eb497dfe50526460a2424600a6a806cbb76c5b0fec9f14623ac59"),
    ("libwinpthread", "14.0.0.r777.g38da246f8-1", "71306805fb4a657a6a4cc3ae59f105c3241d4206dd1ac06ba8852add3d6eeccd"),
    ("lz4", "1.11.1-2", "95df600c6f39d484c3179b6f539303261aab862ca56b2fa620a1dc3d036790d0"),
    ("openjpeg2", "2.5.4-2", "32f8f5dc7df9f1f2d57157717136fbba431e15bc000420c953c00ffdf76ecde4"),
    ("tesseract-ocr", "5.5.5-1", "14354636fd05ffedd35573afeffb9a197fb8ae1d86b98203b8d7dff9393c7cff"),
    ("xz", "5.8.5-1", "b91ecf5279a4840452ecf9c7cf4975bade19d778b0af2e64e64e6adcd2846e08"),
    ("zlib", "1.4-2", "2a065fb3311d6c08bd2c7431a092b912ade08a83954474e06ea4eb0479d908cd"),
    ("zstd", "1.6.0-1", "a923bc374cafd840cc05d7a35cafe84b3a8623469afe47c847ebc77509f82d7d"),
)

MODELS = {
    "eng.traineddata": "7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2",
    "vie.traineddata": "79df64caf7bcfb2a27df5042ecb6121e196eada34da774956995747636d5bfa1",
    "LICENSE": "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30",
}

# Upstream notices omitted from the corresponding MSYS2 binary packages.
EXTRA_NOTICES = {
    "giflib": (
        "https://downloads.sourceforge.net/sourceforge/giflib/giflib-6.x/giflib-6.1.3.tar.gz",
        "b65b66b99f0424b93525f987386f22fc5efb9da2bfc92ad4a532249aaffbab0e",
        ("giflib-6.1.3/COPYING",),
    ),
    "libidn2": (
        "https://ftp.gnu.org/gnu/libidn/libidn2-2.3.8.tar.gz",
        "f557911bf6171621e1f72ff35f5b1825bb35b52ed45325dcdee931e5d3c0787a",
        (
            "libidn2-2.3.8/COPYING",
            "libidn2-2.3.8/COPYING.LESSERv3",
            "libidn2-2.3.8/COPYING.unicode",
            "libidn2-2.3.8/COPYINGv2",
        ),
    ),
    "libwebp": (
        "https://raw.githubusercontent.com/webmproject/libwebp/v1.6.0/PATENTS",
        "cc3273e0694ea5896145e0677699b53471b03ea43021ddc50e7923fbb9f5023c",
        (),
    ),
    "lz4": (
        "https://raw.githubusercontent.com/lz4/lz4/v1.11.1/lib/LICENSE",
        "8b58c446121a109ccf32edc094bba3010a3d85e4ee3702950db55e4d3e87736c",
        (),
    ),
}

# Windows inbox DLLs imported by the pinned binaries.
WINDOWS_DLLS = {
    "advapi32.dll", "bcrypt.dll", "crypt32.dll", "gdi32.dll", "iphlpapi.dll",
    "kernel32.dll", "msvcrt.dll", "ole32.dll", "secur32.dll", "user32.dll",
    "wldap32.dll", "ws2_32.dll", "xmllite.dll",
}


def sha256(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


@contextmanager
def work_directory(prefix):
    # Inherit the workspace ACL so native tools can read the staged files.
    folder = CACHE / f"{prefix}-{uuid4().hex[:12]}"
    folder.mkdir()
    try:
        yield folder
    finally:
        shutil.rmtree(folder)


def fetch(url, digest):
    path = CACHE / f"{digest}-{url.rsplit('/', 1)[-1]}"
    if path.is_file() and sha256(path) == digest:
        return path

    with work_directory("ocr-download") as temp:
        partial = temp / "download"
        for attempt in range(3):
            try:
                with urlopen(url, timeout=60) as response, partial.open("wb") as output:
                    shutil.copyfileobj(response, output)
                if sha256(partial) != digest:
                    raise ValueError(f"SHA-256 mismatch for {url}")
                os.replace(partial, path)
                return path
            except OSError:
                if attempt == 2:
                    raise


def command(args, **kwargs):
    # Preserve stderr for diagnostics from native tools.
    return subprocess.check_output(args, text=True, encoding="utf-8", errors="replace", **kwargs)


def read_package(work, zstd, name, version, digest):
    url = f"{MSYS2}mingw-w64-x86_64-{quote(name)}-{version}-any.pkg.tar.zst"
    archive = fetch(url, digest)
    package = work / name
    package.mkdir()
    tar = SYSTEM32 / "tar.exe"
    if zstd:
        expanded = package / "package.tar"
        command([zstd, "-d", "-q", archive, "-o", expanded])
        archive = expanded
    members = command([tar, "-tf", archive]).splitlines()
    selected = [
        member for member in members
        if re.fullmatch(r"mingw64/bin/[^/]+\.dll", member, re.IGNORECASE)
        or member == "mingw64/bin/tesseract.exe"
        or (member.startswith("mingw64/share/licenses/") and not member.endswith("/"))
    ]
    if not selected:
        raise ValueError(f"No OCR files or licenses in {url}")
    command([tar, "-xf", archive, "-C", package, *selected])
    return name, package, url


def stage_binaries(out, packages, objdump):
    binaries = {}
    for name, package, _ in packages:
        for file in (package / "mingw64/bin").glob("*"):
            key = file.name.lower()
            if key in binaries:
                raise ValueError(f"Multiple package providers for {file.name}")
            binaries[key] = (file, name)

    pending = ["tesseract.exe"]
    copied = set()
    owners = {}
    while pending:
        name = pending.pop()
        if name in copied or name in WINDOWS_DLLS or name.startswith("api-ms-win-"):
            continue
        if name not in binaries:
            raise ValueError(f"Missing imported DLL: {name}")
        file, owner = binaries[name]
        imports = command([objdump, "-p", file])
        if "file format pei-x86-64" not in imports:
            raise ValueError(f"Expected Windows x64 executable or DLL: {file}")
        pending.extend(dll.lower() for dll in re.findall(r"DLL Name:\s*(\S+)", imports))
        shutil.copy2(file, out / file.name)
        copied.add(name)
        owners.setdefault(owner, []).append(file.name)
    return owners


def stage_licenses(out, packages, owners):
    licenses = out / "licenses" / "OCR"
    licenses.mkdir(parents=True)
    sources = []
    for name, package, url in packages:
        if name not in owners:
            continue
        sources.append(f"{', '.join(sorted(owners[name]))}\n{url}")
        notices = package / "mingw64/share/licenses"
        dest = licenses / name
        if any(notice.is_file() for notice in notices.rglob("*")):
            shutil.copytree(notices, dest)
        elif name not in EXTRA_NOTICES:
            raise ValueError(f"No license for OCR dependency {name}")
        if name in EXTRA_NOTICES:
            notice_url, digest, members = EXTRA_NOTICES[name]
            dest.mkdir(exist_ok=True)
            notice = fetch(notice_url, digest)
            if members:
                for member in members:
                    content = subprocess.check_output([SYSTEM32 / "tar.exe", "-xOf", notice, member])
                    (dest / Path(member).name).write_bytes(content)
            else:
                shutil.copy2(notice, dest / notice_url.rsplit("/", 1)[-1])
            sources.append(f"{name} license: {notice_url}")
    shutil.copy2(fetch(TESSDATA + "LICENSE", MODELS["LICENSE"]), licenses / "tessdata_fast-LICENSE.txt")
    sources.extend(TESSDATA + filename for filename in MODELS)
    (licenses / "SOURCES.txt").write_text("\n\n".join(sources) + "\n", encoding="utf-8")


def main():
    objdump = (
        os.environ.get("OBJDUMP")
        or shutil.which("objdump.exe")
        or shutil.which("x86_64-w64-mingw32-objdump.exe")
    )
    if not objdump:
        raise ValueError("MinGW objdump was not found. Add it to PATH or set OBJDUMP.")

    zstd = None
    if "libzstd" not in command([SYSTEM32 / "tar.exe", "--version"]):
        zstd = shutil.which("zstd.exe")
        if not zstd:
            raise ValueError("Windows tar lacks Zstandard support and zstd.exe was not found.")

    CACHE.mkdir(parents=True, exist_ok=True)
    with work_directory("ocr-stage") as work:
        out = work / "ocr"
        tessdata = out / "tessdata"
        tessdata.mkdir(parents=True)
        with ThreadPoolExecutor(max_workers=8) as pool:
            jobs = [pool.submit(read_package, work, zstd, *spec) for spec in PACKAGES]
            for filename in ("eng.traineddata", "vie.traineddata"):
                shutil.copy2(fetch(TESSDATA + filename, MODELS[filename]), tessdata / filename)
            packages = [job.result() for job in jobs]

        owners = stage_binaries(out, packages, objdump)
        stage_licenses(out, packages, owners)
        env = os.environ.copy()
        env["PATH"] = str(SYSTEM32)
        version = command([out / "tesseract.exe", "--version"], env=env, cwd=out)
        print(version.splitlines()[0])
        size = sum(file.stat().st_size for file in out.rglob("*") if file.is_file())

        # Keep the last usable payload if fetching, validation or publication fails.
        dest = REDIST / "ocr"
        previous = work / "previous"
        if dest.exists():
            dest.rename(previous)
        try:
            out.rename(dest)
        except OSError:
            if previous.exists():
                previous.rename(dest)
            raise
        print(f"OCR redistributables ready in {dest}: {size:,} bytes ({size / 1024**2:.2f} MiB)")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(f"Could not prepare OCR redistributables: {error}")
