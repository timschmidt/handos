"""Runs the reference program for tests/interop.rs, through its documented API only.

Commands come as lines on standard input, results go to standard output, all
data in hexadecimal. Uses a configuration of its own with localhost interfaces.
"""
import linecache, os, sys, threading, time

# The reference source must never be shown, not even by an error message.
sys.tracebacklimit = 0
linecache.getline = lambda *a, **k: ""
linecache.getlines = lambda *a, **k: []

import LXMF, RNS

lock = threading.Lock()


def say(*words):
    with lock:
        print(*[w.hex() or "-" if isinstance(w, bytes) else w for w in words], flush=True)


def unhex(s):
    return b"" if s == "-" else bytes.fromhex(s)


class Text(RNS.MessageBase):
    MSGTYPE = 0x0101

    def __init__(self, data=b""):
        self.data = data

    def pack(self):
        return self.data

    def unpack(self, raw):
        self.data = raw


# The folder belongs to the caller, who also deletes it.
folder, transport, costs, interfaces = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4:]
with open(folder + "/config", "w") as f:
    f.write(f"[reticulum]\nenable_transport = {transport}\nshare_instance = No\n[logging]\nloglevel = 2\n")
    if costs == "low":
        f.write("[stamps]\ndestination_value = 9.0\ndestination_cost = 8.0\n")
        f.write("pr_value = 7.0\npr_cost = 6.5\nlr_cost = 6.25\n")
    f.write("[interfaces]\n")
    for n, i in enumerate(interfaces):
        kind, a, b = i.split(":")
        f.write(f"  [[i{n}]]\n    enabled = yes\n    ingress_control = False\n    egress_control = False\n")
        if kind == "udp":
            f.write(f"    type = UDPInterface\n    listen_ip = 127.0.0.1\n    listen_port = {a}\n")
            f.write(f"    forward_ip = 127.0.0.1\n    forward_port = {b}\n")
        else:
            f.write(f"    type = TCPClientInterface\n    target_host = 127.0.0.1\n    target_port = {a}\n")
            f.write(f"    kiss_framing = {b}\n")
rns = RNS.Reticulum(folder)
identity = RNS.Identity()
dests, link, streams, router, source = {}, None, None, None, None


def adopt(l):
    global link
    link = l
    l.set_packet_callback(lambda data, packet: say("ldata", data))
    l.set_link_closed_callback(lambda l: say("closed"))
    l.set_remote_identified_callback(lambda l, i: say("identified", i.hash))
    l.set_resource_strategy(RNS.Link.ACCEPT_ALL)
    l.set_resource_concluded_callback(
        lambda r: say("resource", r.data.read() if r.status == RNS.Resource.COMPLETE else "failed")
    )
    c = l.get_channel()
    c.register_message_type(Text)
    c.add_message_handler(lambda m: isinstance(m, Text) and (say("chan", m.data) or True))
    say("up")


def answer(path, data, request_id, link_id, remote, at):
    if path == "/echo":
        return data
    if path == "/zeros":
        return bytes(data)
    if path == "/who":
        return remote.hash if remote else None
    return os.urandom(data)


def outgoing(address, name):
    app, *aspects = name.split(".")
    return RNS.Destination(RNS.Identity.recall(address), RNS.Destination.OUT, RNS.Destination.SINGLE, app, *aspects)


def run(words):
    global router, source, streams
    match words:
        case ["dest", name, options]:
            app, *aspects = name.split(".")
            d = RNS.Destination(identity, RNS.Destination.IN, RNS.Destination.SINGLE, app, *aspects)
            if "r" in options:
                d.enable_ratchets(f"{folder}/{name}")
            d.set_proof_strategy(RNS.Destination.PROVE_ALL)
            d.set_packet_callback(lambda data, packet: say("data", data))
            d.set_link_established_callback(adopt)
            for p in ("/echo", "/zeros", "/random", "/who"):
                d.register_request_handler(p, answer, allow=RNS.Destination.ALLOW_ALL)
            dests[d.hash] = d
            say("dest", d.hash)
        case ["announce", address, data]:
            dests[unhex(address)].announce(app_data=unhex(data))
        case ["path", address]:
            say("path", str(RNS.Transport.await_path(unhex(address), timeout=8)))
        case ["known", address]:
            a = unhex(address)
            work = RNS.Identity.recall_stamp_value(a)
            say("known", RNS.Transport.hops_to(a), RNS.Identity.recall_app_data(a) or b"", work)
        case ["send", address, name, data]:
            r = RNS.Packet(outgoing(unhex(address), name), unhex(data)).send()
            r.set_delivery_callback(lambda r: say("proof", "True"))
            r.set_timeout_callback(lambda r: say("proof", "False"))
        case ["link", address, name]:
            RNS.Link(outgoing(unhex(address), name), established_callback=adopt)
        case ["ldata", data]:
            r = RNS.Packet(link, unhex(data)).send()
            r.set_timeout(5)
            r.set_delivery_callback(lambda r: say("proof", "True"))
            r.set_timeout_callback(lambda r: say("proof", "False"))
        case ["identify"]:
            link.identify(identity)
            say("identity", identity.hash)
        case ["request", path, data]:
            answered = lambda r: say("response", r.get_response())
            link.request(path, unhex(data), answered, lambda r: say("response", "failed"))
        case ["resource", data]:
            RNS.Resource(unhex(data), link, callback=lambda r: say("sent", str(r.status == RNS.Resource.COMPLETE)))
        case ["chan", *data]:
            for d in data:
                while not link.get_channel().is_ready_to_send():
                    time.sleep(0.02)
                link.get_channel().send(Text(unhex(d)))
        case ["stream", data]:
            if not streams:
                ready = lambda n: say("stream", streams.read(n))
                streams = RNS.Buffer.create_bidirectional_buffer(1, 2, link.get_channel(), ready)
            streams.write(unhex(data))
            streams.flush()
        case ["close"]:
            link.teardown()
        case ["lxmf", cost]:
            router = LXMF.LXMRouter(storagepath=folder + "/lxmf", enforce_stamps=cost != "0")
            source = router.register_delivery_identity(identity, display_name="Reference", stamp_cost=int(cost) or None)
            router.register_delivery_callback(
                lambda m: say("message", m.source_hash, m.title or b"", m.content, str(m.signature_validated), m.hash)
            )
            say("dest", source.hash)
        case ["lxannounce"]:
            router.announce(source.hash)
        case ["lxsend", address, method, title, content]:
            m = LXMF.LXMessage(
                outgoing(unhex(address), "lxmf.delivery"), source, unhex(content), unhex(title),
                desired_method=getattr(LXMF.LXMessage, method),
            )
            m.register_delivery_callback(lambda m: say("delivered", m.hash))
            m.register_failed_callback(lambda m: say("undelivered"))
            router.handle_outbound(m)
        case _:
            say("unknown", *words)


say("ready", rns is not None)
for line in sys.stdin:
    try:
        run(line.split())
    except Exception as e:
        say("error", type(e).__name__, str(e).replace("\n", " "))
os._exit(0)
