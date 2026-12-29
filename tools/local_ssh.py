"""Check a local JIALAT binary with disposable OpenSSH identities on loopback."""
import json
import os
from pathlib import Path
import shlex
import shutil
import socket
import subprocess
import sys
import tempfile

METHODS = ("info", "disk", "memory", "uptime", "cpuTemperature")


def executable(name):
    found = shutil.which(name)
    if not found:
        raise SystemExit(f"Missing executable {name}")
    return Path(found).resolve(strict=True)


def setup(root, binary):
    for key in ("server", "client"):
        subprocess.run([executable("ssh-keygen"), "-q", "-t", "ed25519", "-N", "",
                        "-f", root / key, "-C", "local-fixture"], check=True, timeout=15)
    (root / "known").write_text("local-fixture " + (root / "server.pub").read_text())
    # Only execute the five fixed telemetry requests. Never evaluate input.
    force = root / "dispatch"
    commands = ["#!/bin/sh", 'case "$SSH_ORIGINAL_COMMAND" in']
    for method in METHODS:
        args = ["info"] if method == "info" else ["eval", f"os.{method}()", "--os"]
        expected = shlex.join(["jialat", *args])
        commands.append(f"{shlex.quote(expected)}) exec {shlex.join([str(binary), *args])} ;;")
    force.write_text("\n".join(commands + ["*) exit 1 ;;", "esac", ""]))
    force.chmod(0o700)
    (root / "sshd.conf").write_text(f"""HostKey "{root}/server"
AuthorizedKeysFile "{root}/client.pub"
PidFile "{root}/server.pid"
PasswordAuthentication no
KbdInteractiveAuthentication no
PubkeyAuthentication yes
UsePAM no
PermitRootLogin no
DisableForwarding yes
PermitTTY no
PermitUserRC no
ForceCommand {shlex.quote(str(force))}
""")


def check(root, binary, method, scenario="trusted"):
    # Only accept a single local connection. No system SSH service or user
    # configuration is modified. Both processes exit after this one request.
    with socket.socket() as server:
        server.bind(("127.0.0.1", 0))
        server.listen(1)
        server.settimeout(8)
        config = root / "ssh.conf"
        config.write_text(f"""Host local-fixture
  HostName 127.0.0.1
  Port {server.getsockname()[1]}
  HostKeyAlias local-fixture
  UserKnownHostsFile "{root}/known"
  GlobalKnownHostsFile /dev/null
  IdentityFile "{root}/client"
  IdentitiesOnly yes
  IdentityAgent none
  VerifyHostKeyDNS no
  UpdateHostKeys no
  ControlMaster no
""")
        source = ["eval", f"remote.{method}()"]
        if method == "info":
            source = [Path(__file__).resolve().parents[1] / "examples/remote.jlt",
                      "--require-permissions"]
        args = [binary, *source, "--allow", f"remote.{method}",
                "--ssh-client", executable("ssh"), "--ssh-config", config,
                "--ssh-host", "local-fixture", "--deadline-ms", "12000"]
        with subprocess.Popen(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as client:
            conn, _ = server.accept()
            server.close()
            if scenario == "disconnected":
                conn.close()
                out, _ = client.communicate(timeout=15)
                if client.returncode != 1 or out:
                    raise RuntimeError("unexpected output after disconnect")
                return
            with conn, subprocess.Popen([executable("sshd"), "-i", "-e", "-f", root / "sshd.conf"],
                                        stdin=conn, stdout=conn, stderr=subprocess.DEVNULL) as peer:
                conn.close()
                try:
                    out, _ = client.communicate(timeout=15)
                    peer.wait(timeout=8)
                finally:
                    for proc in (client, peer):
                        if proc.poll() is None:
                            proc.kill()
    if scenario == "untrusted":
        if client.returncode != 1 or out:
            raise RuntimeError("unverified host did not fail closed")
        return
    if client.returncode:
        raise RuntimeError(f"loopback SSH failed for {method}")
    reply = json.loads(out)
    if method == "info" and reply != json.loads(subprocess.check_output([binary, "info"])):
        raise RuntimeError("different remote system info")
    print(f"remote.{method} passed")


def main(binary):
    if os.geteuid() == 0:
        raise SystemExit("Run the disposable SSH check as an ordinary user")
    with tempfile.TemporaryDirectory(prefix="jialat-ssh-") as directory:
        root = Path(directory)
        setup(root, binary)
        for method in METHODS:
            check(root, binary, method)
        check(root, binary, "info", scenario="disconnected")
        print("dropped connection rejected")
        (root / "known").write_text("")
        check(root, binary, "info", scenario="untrusted")
        print("unknown host rejected")


if __name__ == "__main__":
    main(executable(sys.argv[1] if len(sys.argv) > 1 else "jialat"))
