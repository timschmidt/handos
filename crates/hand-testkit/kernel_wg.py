"""Set up the kernel's own WireGuard as the other side of a test.

  kernel_wg.py set NAME PRIVATE PORT PEER SHARED ALLOWED ADDRESS
  kernel_wg.py want NAME PEER ENDPOINT:PORT
  kernel_wg.py show NAME

Keys are base64, SHARED may be empty. Only inside a network namespace of its
own, `unshare -Urn`, where nobody needs rights on the PC and nothing of the PC's
network is seen: it refuses any other. It speaks netlink itself, as the program
`wg` is not installed everywhere. The numbers are those of linux/wireguard.h,
which is under the BSD licence as well.
"""
import base64
import os
import socket
import struct
import subprocess
import sys

GENERIC, CONTROL = 16, 16
REQUEST, ACK, DUMP, NESTED = 1, 4, 0x300, 0x8000


def attr(kind, data):
    return struct.pack("HH", 4 + len(data), kind) + data + bytes(-len(data) % 4)


def attrs(data):
    out = {}
    while len(data) >= 4:
        n, kind = struct.unpack_from("HH", data)
        out[kind & 0x3FFF] = data[4:n]
        data = data[(n + 3) & ~3 :]
    return out


def ask(s, family, command, version, body, flags):
    """The attributes of the last answer."""
    head = struct.pack("BBH", command, version, 0)
    s.send(struct.pack("IHHII", 20 + len(body), family, REQUEST | flags, 1, 0) + head + body)
    last = b""
    while True:
        data = s.recv(65536)
        while data:
            n, kind = struct.unpack_from("IH", data)
            if kind in (2, 3):
                error = struct.unpack_from("i", data, 16)[0] if kind == 2 else 0
                if error:
                    raise OSError(-error, os.strerror(-error))
                return attrs(last)
            last, data = data[20:n], data[(n + 3) & ~3 :]


def endpoint(text):
    ip, port = text.rsplit(":", 1)
    return struct.pack("=H", socket.AF_INET) + struct.pack("!H4s8x", int(port), socket.inet_aton(ip))


def main():
    outside = os.readlink("/proc/self/ns/net") == os.environ.get("OUTER_NET", "")
    if "OUTER_NET" not in os.environ or outside:
        sys.exit("only inside a network namespace of its own")
    what, name, *rest = sys.argv[1:]
    if what == "set":
        subprocess.run(["ip", "link", "add", name, "type", "wireguard"], check=True)
    s = socket.socket(socket.AF_NETLINK, socket.SOCK_RAW, GENERIC)
    s.bind((0, 0))
    family = struct.unpack("H", ask(s, CONTROL, 3, 1, attr(2, b"wireguard\0"), ACK)[1][:2])[0]
    device = attr(2, name.encode() + b"\0")
    key = base64.b64decode
    if what == "set":
        private, port, peer, shared, allowed, address = rest
        nets = b""
        for net in allowed.split(","):
            ip, bits = net.split("/")
            one = attr(1, struct.pack("H", socket.AF_INET)) + attr(2, socket.inet_aton(ip)) + attr(3, bytes([int(bits)]))
            nets += attr(NESTED, one)
        other = attr(1, key(peer)) + (attr(2, key(shared)) if shared else b"") + attr(9 | NESTED, nets)
        body = device + attr(3, key(private)) + attr(6, struct.pack("H", int(port))) + attr(8 | NESTED, attr(NESTED, other))
        ask(s, family, 1, 1, body, ACK)
        subprocess.run(["ip", "address", "add", address, "dev", name], check=True)
        subprocess.run(["ip", "link", "set", name, "up"], check=True)
    elif what == "want":
        peer, where = rest
        ask(s, family, 1, 1, device + attr(8 | NESTED, attr(NESTED, attr(1, key(peer)) + attr(4, endpoint(where)))), ACK)
    else:
        peer = attrs(attrs(ask(s, family, 0, 1, device, ACK | DUMP)[8])[0])
        at = peer.get(4, b"")
        where = f"{socket.inet_ntoa(at[4:8])}:{struct.unpack_from('!H', at, 2)[0]}" if len(at) >= 8 else "-"
        seconds, _ = struct.unpack("qq", peer[6][:16])
        received, sent = struct.unpack("Q", peer[7])[0], struct.unpack("Q", peer[8])[0]
        print(f"endpoint={where} handshake={seconds} received={received} sent={sent}")


main()
