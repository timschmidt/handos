"""A small SSH server for the tests, with the logins that OpenSSH offers only when run by root.

Needs the paramiko library. Arguments: port, folder with the host key, and what it accepts.
It runs no commands: it answers them itself. It listens on 127.0.0.1 only.
"""
import socket
import sys
import threading
import paramiko
from paramiko.common import AUTH_FAILED, AUTH_PARTIALLY_SUCCESSFUL, AUTH_SUCCESSFUL, OPEN_SUCCEEDED

port, folder, mode = int(sys.argv[1]), sys.argv[2], sys.argv[3]
key = paramiko.Ed25519Key(filename=folder + "/host")


class Server(paramiko.ServerInterface):
    round = 0

    def get_allowed_auths(self, user):
        return {"password": "password", "both": "keyboard-interactive,password", "banner": "password"}.get(
            mode, "keyboard-interactive")

    def get_banner(self):
        return ("Welcome \u00e4\r\n" + "x" * 3000 + "\r\n", "en") if mode == "banner" else (None, None)

    def check_auth_password(self, user, password):
        return AUTH_SUCCESSFUL if password == "correct horse \u00e4" else AUTH_FAILED

    def check_auth_interactive(self, user, submethods):
        if mode == "code":
            return paramiko.InteractiveQuery("Login", "Two things", ("Password: ", False), ("Code: ", True))
        return paramiko.InteractiveQuery("", "", ("Password: ", False))

    def check_auth_interactive_response(self, responses):
        self.round += 1
        if mode == "code":
            return AUTH_SUCCESSFUL if responses == ["one", "two"] else AUTH_FAILED
        if mode == "steps":
            if self.round == 1 and responses == ["first"]:
                return paramiko.InteractiveQuery("Step 2", "", ("Code: ", True))
            if self.round == 2 and responses == ["second"]:
                return paramiko.InteractiveQuery("Notice", "Your password expires soon")
            return AUTH_SUCCESSFUL if self.round == 3 and responses == [] else AUTH_FAILED
        return AUTH_SUCCESSFUL if responses == ["correct horse \u00e4"] else AUTH_FAILED

    def check_channel_request(self, kind, chanid):
        return OPEN_SUCCEEDED

    def check_channel_exec_request(self, channel, command):
        threading.Thread(target=answer, args=(channel, command), daemon=True).start()
        return True


def answer(channel, command):
    channel.sendall(b"ran " + command)
    channel.send_exit_status(0)
    channel.close()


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
