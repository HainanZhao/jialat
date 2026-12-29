#!/bin/sh
# Install the JIALAT command line tool on macOS or Linux, as `jialat` and `jlt`.
#
#   curl -fsSL https://raw.githubusercontent.com/HainanZhao/jialat/main/install.sh | sh
#
# Optional settings:
#   JIALAT_VERSION   version to install, such as 0.3.0 (default: latest release)
#   JIALAT_BIN       folder for the commands (default: ~/.local/bin)
#   JIALAT_HOME      folder for installed versions (default: ~/.local/share/jialat)
#   JIALAT_BASE_URL  mirror of the GitHub releases page
#
# It needs no root access and changes no shell settings. Earlier versions
# stay in JIALAT_HOME. Install one again to switch back without a download.
set -eu

fail() {
    printf 'jialat install: %s\n' "$1" >&2
    exit 1
}

need() {
    command -v "$1" >/dev/null 2>&1 || fail "$1 is required"
}

# Allow plain HTTP only for a mirror that the user names.
fetch() {
    if [ -n "${JIALAT_BASE_URL:-}" ]; then
        curl -fsSL "$@"
    else
        curl --proto '=https' --tlsv1.2 -fsSL "$@"
    fi
}

sha256() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1"
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1"
    else
        fail "sha256sum or shasum is required to verify the download"
    fi
}

# The whole script is one function, so a partial download runs nothing.
main() {
    [ -n "${HOME:-}" ] || fail "HOME is not set"
    releases=${JIALAT_BASE_URL:-https://github.com/HainanZhao/jialat/releases}
    bin=${JIALAT_BIN:-$HOME/.local/bin}
    home=${JIALAT_HOME:-$HOME/.local/share/jialat}
    case $bin in /*) ;; *) fail "JIALAT_BIN must be an absolute path" ;; esac
    case $home in /*) ;; *) fail "JIALAT_HOME must be an absolute path" ;; esac

    case $(uname -s) in
        Darwin) os=macos ;;
        Linux) os=linux ;;
        *) fail "unsupported system $(uname -s). On Windows, use the zip from $releases" ;;
    esac
    case $(uname -m) in
        x86_64 | amd64) arch=x86_64 ;;
        arm64 | aarch64) arch=aarch64 ;;
        *) fail "unsupported processor $(uname -m)" ;;
    esac
    # A shell under Rosetta reports x86_64 on Apple silicon.
    if [ "$os" = macos ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || true)" = 1 ]; then
        arch=aarch64
    fi

    need curl
    need tar
    version=${JIALAT_VERSION:-}
    if [ -z "$version" ]; then
        # GitHub redirects /latest to /tag/vVERSION.
        url=$(fetch -o /dev/null -w '%{url_effective}' "$releases/latest") ||
            fail "no release found at $releases"
        version=${url##*/}
    fi
    version=${version#v}
    # The version becomes part of a path and a URL.
    printf '%s\n' "$version" | grep -Eqx '[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?' ||
        fail "no release found, or invalid version '$version'"

    link=$bin/jialat
    if [ -e "$link" ] && [ ! -L "$link" ]; then
        fail "$link exists and was not installed by this script. Move it first"
    fi

    target=$home/$version
    if [ ! -x "$target/jialat" ]; then
        name=jialat-$version-$os-$arch.tar.gz
        mkdir -p "$home"
        # Stage next to the target, so the final move cannot cross disks.
        stage=$(mktemp -d "$home/.install.XXXXXX")
        trap 'rm -rf "$stage"' EXIT
        trap 'exit 1' HUP INT TERM
        printf 'Downloading JIALAT %s for %s %s\n' "$version" "$os" "$arch"
        fetch -o "$stage/$name" "$releases/download/v$version/$name" ||
            fail "could not download $name"
        fetch -o "$stage/sum" "$releases/download/v$version/$name.sha256" ||
            fail "could not download the checksum for $name"
        expected=$(cut -d ' ' -f 1 "$stage/sum")
        actual=$(sha256 "$stage/$name" | cut -d ' ' -f 1)
        if [ "${#expected}" -ne 64 ] || [ "$expected" != "$actual" ]; then
            fail "checksum mismatch for $name. Nothing was installed"
        fi
        mkdir "$stage/files"
        tar -xzf "$stage/$name" -C "$stage/files"
        reported=$("$stage/files/jialat" --version) ||
            fail "the downloaded program does not run on this system"
        [ "$reported" = "jialat $version" ] ||
            fail "expected jialat $version, got $reported"
        [ ! -e "$target" ] || fail "$target exists but is incomplete. Remove it and try again"
        mv "$stage/files" "$target"
    fi

    mkdir -p "$bin"
    ln -sfn "$target/jialat" "$link"
    printf 'Installed JIALAT %s at %s\n' "$version" "$link"
    # The short name is optional. Never take it from another program.
    short=$bin/jlt
    current=$(readlink "$short" 2>/dev/null || true)
    case $current in "$home"/*/jialat) ours=yes ;; *) ours=no ;; esac
    if [ "$ours" = yes ] || { [ ! -e "$short" ] && [ ! -L "$short" ]; }; then
        ln -sfn "$target/jialat" "$short"
        printf 'You can also type jlt\n'
    else
        printf 'Kept your existing %s. Use jialat instead\n' "$short"
    fi
    case ":${PATH:-}:" in
        *":$bin:"*) ;;
        *) printf 'Add it to your PATH:\n  export PATH="%s:$PATH"\n' "$bin" ;;
    esac
}

main "$@"
