"""Generate notices for the complete locked graph, including build and target crates."""
import json
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
FILENAME = "THIRD-PARTY-NOTICES.txt"
LLVM = "Apache-2.0 WITH LLVM-exception"
UNICODE = "(MIT OR Apache-2.0) AND Unicode-3.0"
MIT_OPTIONS = {
    "MIT", "MIT OR Apache-2.0", "Apache-2.0 OR MIT", "MIT/Apache-2.0", "Apache-2.0 OR ISC OR MIT",
    "Apache-2.0 / MIT", "Unlicense/MIT", "Unlicense OR MIT",
    "BSD-2-Clause OR MIT OR Apache-2.0", LLVM + " OR Apache-2.0 OR MIT",
}
# These crates offer Apache 2.0 and do not ship standalone license files.
APACHE_OPTIONS = {
    "seccompiler": "Apache-2.0 OR BSD-3-Clause",
    "objc2-core-foundation": "Zlib OR Apache-2.0 OR MIT",
    "objc2-io-kit": "Zlib OR Apache-2.0 OR MIT",
    "r-efi": "MIT OR Apache-2.0 OR LGPL-2.1-or-later",
    "winapi-i686-pc-windows-gnu": "MIT/Apache-2.0",
    "winapi-x86_64-pc-windows-gnu": "MIT/Apache-2.0",
}


def locked_packages():
    data = subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1"], cwd=ROOT)
    metadata = json.loads(data)
    return [p for p in metadata["packages"] if p["id"] != metadata["resolve"]["root"]]


def read(path):
    text = path.read_text(encoding="utf8").strip()
    if not text:
        raise ValueError(f"empty {path.name}")
    return text


def revision(root):
    return json.loads(read(root / ".cargo_vcs_info.json"))["git"]["sha1"]


def terms(package, cranelift, apache):
    name, declared = package["name"], package["license"]
    root = Path(package["manifest_path"]).parent
    files = {p.name.lower(): p for p in root.iterdir() if p.is_file()}
    extras = [read(files[key]) for key in ("copyright", "notice", "notice.txt", "notices.md")
              if key in files]
    if name == "regex-syntax":
        extras.append(read(root / "src/unicode_tables/LICENSE-UNICODE"))
    if name == "ring" and declared == "Apache-2.0 AND ISC":
        notices = ("LICENSE", "LICENSE-BoringSSL", "LICENSE-other-bits",
                   "src/polyfill/once_cell/LICENSE-APACHE", "src/polyfill/once_cell/LICENSE-MIT")
        return declared, [read(root / key) for key in notices] + extras
    if declared in {"ISC", "CDLA-Permissive-2.0", "BSD-3-Clause"}:
        return declared, [read(files["license"] if "license" in files else files["license.txt"]), *extras]
    if name == "ryu" and declared == "Apache-2.0 OR BSL-1.0":
        return "Apache-2.0", [read(root / "LICENSE-APACHE"), *extras]
    if name in APACHE_OPTIONS and declared == APACHE_OPTIONS[name]:
        if name == "r-efi":
            authors = read(root / "AUTHORS")
            credits = authors.partition("COPYRIGHT:")[2].partition("AUTHORS:")[0].strip()
            if "Copyright" not in credits:
                raise ValueError("missing r-efi copyright notice")
            extras.append("COPYRIGHT: " + credits)
        return "Apache-2.0", [read(apache), *extras]
    if declared == LLVM:
        # Some workspace crates omit the shared license. Require a matching
        # upstream revision before using the copy shipped with Cranelift.
        if "license" not in files and revision(root) != revision(cranelift):
            raise ValueError(f"no matching LLVM exception text for {name}")
        text = read(files.get("license", cranelift / "LICENSE"))
        if "LLVM Exceptions" not in text:
            raise ValueError(f"missing LLVM exception for {name}")
        return LLVM, [text, *extras]
    if declared == "Zlib":
        return declared, [read(root / "LICENSE"), *extras]
    if declared in MIT_OPTIONS or declared == UNICODE:
        for key in ("license-mit", "license-mit.txt", "license", "license.txt"):
            if key in files:
                text = read(files[key])
                if "permission is hereby granted" in " ".join(text.lower().split()):
                    if declared == UNICODE:
                        return "MIT AND Unicode-3.0", [text, read(root / "LICENSE-UNICODE"), *extras]
                    return "MIT", [text, *extras]
    raise ValueError(f"review license and notices for {name} {package['version']} ({declared})")


def render(packages):
    roots = {p["name"]: Path(p["manifest_path"]).parent for p in packages}
    # Use a full copy of the standard Apache terms with the appendix.
    apache = roots["cfg-if"] / "LICENSE-APACHE"
    documents = {}
    lines = ["JIALAT third-party notices",
             "All dependencies in Cargo.lock, including build tools and other platforms.",
             "Each entry lists the declared options, terms used and document numbers.", ""]
    for pkg in sorted(packages, key=lambda p: (p["name"], p["version"])):
        selected, texts = terms(pkg, roots["cranelift"], apache)
        refs = [documents.setdefault(t, len(documents) + 1) for t in texts]
        lines.append(f"{pkg['name']} {pkg['version']} | {pkg['license']} | {selected} | "
                     + ", ".join(map(str, refs)))
    for text, number in documents.items():
        lines.extend(["", f"===== Document {number} =====", "", text])
    return ("\n".join(lines) + "\n").encode("utf8")


if __name__ == "__main__":
    sys.stdout.buffer.write(render(locked_packages()))
