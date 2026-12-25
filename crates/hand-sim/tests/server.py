"""A small SSH server for the tests: it asks for a password or for a password and a code, and has
a shell that answers each line in capitals. It listens on 127.0.0.1 only.

Needs the paramiko library. Arguments: port, file with the host key, and "password" or "code".
"""
import socket
import sys
import threading
import paramiko

port, key, mode = int(sys.argv[1]), paramiko.Ed25519Key(filename=sys.argv[2]), sys.argv[3]


class Server(paramiko.ServerInterface):
    def get_allowed_auths(self, user):
        return "password" if mode == "password" else "keyboard-interactive"

    def check_auth_password(self, user, password):
        return paramiko.AUTH_SUCCESSFUL if password == "correct horse" else paramiko.AUTH_FAILED

    def check_auth_interactive(self, user, submethods):
        return paramiko.InteractiveQuery("Two steps", "", ("Password: ", False), ("Code: ", True))

    def check_auth_interactive_response(self, responses):
        return paramiko.AUTH_SUCCESSFUL if responses == ["correct horse", "123456"] else paramiko.AUTH_FAILED

    def check_channel_request(self, kind, chanid):
        return paramiko.OPEN_SUCCEEDED

    def check_channel_pty_request(self, channel, term, width, height, pw, ph, modes):
        return True

    def check_channel_shell_request(self, channel):
        threading.Thread(target=shell, args=(channel,), daemon=True).start()
        return True


def shell(channel):
    channel.sendall(b"ready\r\n")
    line = b""
    while data := channel.recv(100):
        line += data
        if line.endswith(b"\r"):
            channel.sendall(line[:-1].upper() + b"\r\n")
            line = b""


def serve(sock):
    try:
        t = paramiko.Transport(sock)
        t.add_server_key(key)
        t.start_server(server=Server())
        t.join()
    except (EOFError, paramiko.SSHException, OSError):
        pass


listener = socket.create_server(("127.0.0.1", port))
while True:
    threading.Thread(target=serve, args=(listener.accept()[0],), daemon=True).start()
