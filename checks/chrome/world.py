"""Runs the checks of this folder where Katik and Chrome can reach only sites that the checks control.

A network of its own, with public and private addresses on this machine, names in /etc/hosts and a certificate
authority that the system trusts. The programs under test know nothing about it.
"""

import os
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).parent
ROOT = HERE.parent.parent
AUTHORITIES = "/etc/ssl/certs/ca-certificates.crt"

SITE, SITE_V6, OTHER, SILENT = "93.184.216.34", "2606:2800:220:1::1", "151.101.1.140", "198.41.0.4"
PRIVATE = [
    *("10.0.0.5", "100.64.0.1", "169.254.169.254", "172.16.0.1", "192.168.1.1", "198.18.0.1", "203.0.113.9"),
    *("240.0.0.1", "fd00::5", "fe80::5", "64:ff9b::a00:5", "2002:a00:5::1", "2001:db8::5"),
]
NAMES = {
    "site.example": [SITE],
    "www.site.example": [SITE],
    "both.example": [SITE, SITE_V6],
    "other.example": [OTHER],
    "silent.example": [SILENT],
    "closed.example": [OTHER],
    "untrusted.example": [SITE],
    "inside.example": ["10.0.0.5"],
    "inside-v6.example": ["fd00::5"],
    "myself.example": ["127.0.0.1"],
    "mixed.example": ["10.0.0.5", SITE],
}


def main() -> int:
    with tempfile.TemporaryDirectory(prefix="katik-world-") as folder:
        world = Path(folder)
        certificates(world)
        hosts = [f"{address} {name}" for name, addresses in NAMES.items() for address in addresses]
        (world / "hosts").write_text("\n".join(["127.0.0.1 localhost", "::1 localhost", *hosts, ""]))
        inside = [
            *("bwrap", "--unshare-user", "--unshare-net", "--unshare-pid", "--uid", "0", "--gid", "0"),
            *("--cap-add", "CAP_NET_ADMIN", "--cap-add", "CAP_NET_BIND_SERVICE", "--die-with-parent"),
            *("--dev-bind", "/", "/", "--proc", "/proc", "--tmpfs", "/tmp", "--bind", folder, folder),
            *("--ro-bind", f"{folder}/hosts", "/etc/hosts", "--ro-bind", f"{folder}/authorities.pem", AUTHORITIES),
            *(sys.executable, "-m", "pytest", "-q", "-p", "no:cacheprovider", str(HERE), *sys.argv[1:]),
        ]
        examples = ROOT / "target/debug/examples"
        environment = os.environ | {"WORLD": folder, "SEND": str(examples / "send"), "RENDER": str(examples / "render")}
        environment.setdefault("BROWSER", "/usr/local/bin/lightpanda")
        return subprocess.run(inside, env=environment, cwd=ROOT, check=False).returncode


def certificates(world: Path) -> None:
    """Make an authority, a certificate for every name, and one that nobody vouches for."""

    def openssl(*arguments: str) -> None:
        subprocess.run(["openssl", *arguments], cwd=world, check=True, capture_output=True)

    key = ("-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes", "-days", "30")
    openssl("req", "-x509", *key, "-subj", "/CN=World", "-keyout", "authority.key", "-out", "authority.pem")
    names = ",".join([*(f"DNS:{name}" for name in NAMES), f"IP:{SITE}", *(f"IP:{address}" for address in PRIVATE)])
    openssl("req", "-x509", *key, "-subj", "/CN=site.example", "-addext", f"subjectAltName={names}",
            "-addext", "basicConstraints=critical,CA:FALSE", "-addext", "keyUsage=digitalSignature",
            "-CA", "authority.pem", "-CAkey", "authority.key", "-keyout", "site.key", "-out", "site.pem")  # fmt: skip
    openssl("req", "-x509", *key, "-subj", "/CN=untrusted.example", "-addext", "subjectAltName=DNS:untrusted.example",
            "-keyout", "untrusted.key", "-out", "untrusted.pem")  # fmt: skip
    (world / "authorities.pem").write_bytes(Path(AUTHORITIES).read_bytes() + (world / "authority.pem").read_bytes())


if __name__ == "__main__":
    sys.exit(main())
